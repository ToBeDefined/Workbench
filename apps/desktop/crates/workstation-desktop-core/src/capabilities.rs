use workstation_protocol::{CapabilityManifest, DriverDescriptor};

/// Lifecycle status of backend capability discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CapabilityDiscoveryStatus {
    /// No manifest has been fetched yet (initial or disconnected state).
    #[default]
    Unknown,
    /// A `system.capabilities` request is in flight for the current connection epoch.
    Loading,
    /// A valid `CapabilityManifest` has been received from the server.
    Ready,
    /// Server does not support `system.capabilities` (or fetch failed); using safe fallback defaults.
    Fallback,
}

/// Pure MVI state for discovered backend capabilities and agent drivers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CapabilityState {
    pub status: CapabilityDiscoveryStatus,
    pub manifest: Option<CapabilityManifest>,
    pub last_error: Option<String>,
    pub last_epoch: u64,
}

/// Events processed by `reduce_capabilities`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapabilityEvent {
    /// Transport disconnected or switched to a new connection epoch.
    ConnectionReset { epoch: u64 },
    /// A `system.capabilities` RPC fetch has been dispatched for `epoch`.
    FetchStarted { epoch: u64 },
    /// `system.capabilities` succeeded for `epoch`.
    FetchSucceeded {
        epoch: u64,
        manifest: CapabilityManifest,
    },
    /// `system.capabilities` failed for `epoch`.
    FetchFailed {
        epoch: u64,
        code: String,
        message: String,
    },
}

/// Pure reducer updating `CapabilityState` while ignoring stale connection epochs.
pub fn reduce_capabilities(state: &mut CapabilityState, event: CapabilityEvent) {
    match event {
        CapabilityEvent::ConnectionReset { epoch } => {
            if epoch < state.last_epoch {
                return;
            }
            state.last_epoch = epoch;
            state.status = CapabilityDiscoveryStatus::Unknown;
            state.manifest = None;
            state.last_error = None;
        }
        CapabilityEvent::FetchStarted { epoch } => {
            if epoch < state.last_epoch {
                return;
            }
            state.last_epoch = epoch;
            if state.status != CapabilityDiscoveryStatus::Ready {
                state.status = CapabilityDiscoveryStatus::Loading;
            }
            state.last_error = None;
        }
        CapabilityEvent::FetchSucceeded { epoch, manifest } => {
            if epoch < state.last_epoch {
                return;
            }
            state.last_epoch = epoch;
            state.status = CapabilityDiscoveryStatus::Ready;
            state.manifest = Some(manifest);
            state.last_error = None;
        }
        CapabilityEvent::FetchFailed {
            epoch,
            code,
            message,
        } => {
            if epoch < state.last_epoch {
                return;
            }
            state.last_epoch = epoch;
            state.status = CapabilityDiscoveryStatus::Fallback;
            state.manifest = None;
            if code == "METHOD_NOT_FOUND" {
                state.last_error = Some(
                    "服务端版本较旧（未实现 system.capabilities），已自动降级为内置默认能力"
                        .to_string(),
                );
            } else if message.trim().is_empty() {
                state.last_error = Some(code);
            } else {
                state.last_error = Some(message);
            }
        }
    }
}

impl CapabilityState {
    /// Returns true if the given capability module is supported.
    /// During `Unknown`, `Loading`, or `Fallback`, returns `true` so older/disconnected servers degrade gracefully.
    pub fn has_capability(&self, capability_id: &str) -> bool {
        match &self.manifest {
            Some(m) if self.status == CapabilityDiscoveryStatus::Ready => {
                m.has_capability(capability_id)
            }
            _ => true,
        }
    }

    /// Returns true if the given RPC method is supported (optimistic during fallback/unknown).
    pub fn supports_method(&self, method: &str) -> bool {
        match &self.manifest {
            Some(m) if self.status == CapabilityDiscoveryStatus::Ready => m.supports_method(method),
            _ => true,
        }
    }

    /// Returns discovered drivers when ready, or empty slice when in fallback/unknown state.
    pub fn discovered_drivers(&self) -> &[DriverDescriptor] {
        match &self.manifest {
            Some(m) if self.status == CapabilityDiscoveryStatus::Ready => &m.drivers,
            _ => &[],
        }
    }

    /// Builds driver pill options `(value, label)` for standard task launch / capsule handoff selectors.
    /// Falls back cleanly to built-in defaults when disconnected or connected to an older server.
    pub fn driver_options(&self, compact: bool) -> Vec<(String, String)> {
        let discovered = self.discovered_drivers();
        if discovered.is_empty() {
            return if compact {
                vec![
                    ("omp-rpc".into(), "omp".into()),
                    ("acp".into(), "ACP Agent".into()),
                ]
            } else {
                vec![
                    ("omp-rpc".into(), "omp（主力）".into()),
                    ("acp".into(), "ACP 协议 Agent".into()),
                ]
            };
        }

        discovered
            .iter()
            .map(|d| {
                let base = if compact {
                    compact_driver_label(d)
                } else if !d.label.trim().is_empty() {
                    d.label.clone()
                } else {
                    d.id.clone()
                };
                let label = if d.available {
                    base
                } else {
                    format!("{base} (未就绪)")
                };
                (d.id.clone(), label)
            })
            .collect()
    }

    /// Builds driver pill options `(value, label)` for Workflow Studio node inspector and launch modal.
    /// Includes quick ACP presets when the server advertises an `"acp"` driver with custom command support.
    pub fn studio_driver_options(&self, include_inherit: bool) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if include_inherit {
            out.push((String::new(), "继承".to_string()));
        }
        let discovered = self.discovered_drivers();
        if discovered.is_empty() {
            out.push(("omp-rpc".into(), "omp".into()));
            if include_inherit {
                out.push(("acp:claude".into(), "Claude".into()));
                out.push(("acp:codex".into(), "Codex".into()));
            } else {
                out.push(("acp:claude".into(), "Claude ACP".into()));
                out.push(("acp:codex".into(), "Codex ACP".into()));
            }
            return out;
        }

        for d in discovered {
            if d.id == "acp" && d.supports_custom_command {
                if include_inherit {
                    out.push(("acp:claude".into(), "Claude".into()));
                    out.push(("acp:codex".into(), "Codex".into()));
                } else {
                    out.push(("acp:claude".into(), "Claude ACP".into()));
                    out.push(("acp:codex".into(), "Codex ACP".into()));
                }
            } else {
                let base = compact_driver_label(d);
                let label = if d.available {
                    base
                } else {
                    format!("{base} (未就绪)")
                };
                out.push((d.id.clone(), label));
            }
        }
        out
    }

    /// Concise status line for Settings / Diagnostics UI.
    pub fn summary_line(&self) -> String {
        match (&self.status, &self.manifest) {
            (CapabilityDiscoveryStatus::Ready, Some(m)) => {
                let mod_count = m.capabilities.len();
                let method_count: usize = m.capabilities.iter().map(|c| c.methods.len()).sum();
                let drv_summary: Vec<String> = m
                    .drivers
                    .iter()
                    .map(|d| {
                        if d.available {
                            format!("{} ✓", d.id)
                        } else {
                            format!("{} ✗", d.id)
                        }
                    })
                    .collect();
                format!(
                    "动态发现就绪：{} 个能力模块 ({} RPC) · 协议 v{} · 驱动 [{}]",
                    mod_count,
                    method_count,
                    m.protocol_version,
                    drv_summary.join(", ")
                )
            }
            (CapabilityDiscoveryStatus::Loading, _) => "正在向服务端发现能力清单…".to_string(),
            (CapabilityDiscoveryStatus::Fallback, _) => {
                if let Some(err) = &self.last_error {
                    format!("能力发现降级模式（使用内置默认）：{err}")
                } else {
                    "能力发现降级模式（使用内置默认驱动与模块）".to_string()
                }
            }
            _ => "尚未获取服务端能力清单（连接后自动发现，当前使用内置默认）".to_string(),
        }
    }
}

fn compact_driver_label(d: &DriverDescriptor) -> String {
    if d.id == "omp-rpc" {
        "omp".to_string()
    } else if d.id == "acp" {
        "ACP Agent".to_string()
    } else if !d.label.trim().is_empty() {
        d.label.clone()
    } else {
        d.id.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use workstation_protocol::CapabilityDescriptor;

    fn sample_manifest(with_gitops: bool, omp_available: bool) -> CapabilityManifest {
        let mut capabilities = vec![
            CapabilityDescriptor {
                id: "system".into(),
                name: "System".into(),
                description: "System RPCs".into(),
                methods: vec!["system.health".into(), "system.capabilities".into()],
                required_scopes: vec!["local:read".into()],
            },
            CapabilityDescriptor {
                id: "workflow".into(),
                name: "Workflow".into(),
                description: "Workflow RPCs".into(),
                methods: vec!["workflow.applySpec".into()],
                required_scopes: vec!["task:submit".into()],
            },
        ];
        if with_gitops {
            capabilities.push(CapabilityDescriptor {
                id: "gitops".into(),
                name: "GitOps".into(),
                description: "GitOps RPCs".into(),
                methods: vec!["repo.diff".into(), "mr.list".into()],
                required_scopes: vec!["repo:read".into()],
            });
        }
        CapabilityManifest {
            schema_version: 1,
            engine: "rust-workstation-server".into(),
            server_version: "1.0.0".into(),
            protocol_version: 1,
            capabilities,
            drivers: vec![
                DriverDescriptor {
                    id: "omp-rpc".into(),
                    label: "omp RPC (主力)".into(),
                    aliases: vec![],
                    available: omp_available,
                    binary_path: None,
                    capabilities: vec!["streaming".into()],
                    supports_custom_command: true,
                },
                DriverDescriptor {
                    id: "acp".into(),
                    label: "通用 ACP stdio Agent".into(),
                    aliases: vec!["acp-v1".into()],
                    available: true,
                    binary_path: None,
                    capabilities: vec!["stdio".into()],
                    supports_custom_command: true,
                },
            ],
        }
    }

    #[test]
    fn reducer_handles_lifecycle_and_ignores_stale_epochs() {
        let mut st = CapabilityState::default();
        assert_eq!(st.status, CapabilityDiscoveryStatus::Unknown);
        assert!(st.has_capability("gitops"));
        assert_eq!(st.driver_options(false).len(), 2);

        reduce_capabilities(&mut st, CapabilityEvent::FetchStarted { epoch: 2 });
        assert_eq!(st.status, CapabilityDiscoveryStatus::Loading);
        assert_eq!(st.last_epoch, 2);

        // Stale epoch 1 failure must be ignored
        reduce_capabilities(
            &mut st,
            CapabilityEvent::FetchFailed {
                epoch: 1,
                code: "TIMEOUT".into(),
                message: "old".into(),
            },
        );
        assert_eq!(st.status, CapabilityDiscoveryStatus::Loading);

        // Current epoch succeeds without gitops and with unavailable omp-rpc
        reduce_capabilities(
            &mut st,
            CapabilityEvent::FetchSucceeded {
                epoch: 2,
                manifest: sample_manifest(false, false),
            },
        );
        assert_eq!(st.status, CapabilityDiscoveryStatus::Ready);
        assert!(st.has_capability("workflow"));
        assert!(!st.has_capability("gitops"));
        assert!(st.supports_method("workflow.applySpec"));
        assert!(!st.supports_method("mr.list"));

        let opts = st.driver_options(false);
        assert_eq!(opts[0].0, "omp-rpc");
        assert!(opts[0].1.contains("未就绪"));
        assert_eq!(opts[1].0, "acp");
        assert!(!opts[1].1.contains("未就绪"));
        assert!(st.summary_line().contains("2 个能力模块"));

        // Connection reset bumps epoch and restores optimistic fallback
        reduce_capabilities(&mut st, CapabilityEvent::ConnectionReset { epoch: 3 });
        assert_eq!(st.status, CapabilityDiscoveryStatus::Unknown);
        assert!(st.has_capability("gitops"));
    }

    #[test]
    fn older_server_method_not_found_degrades_gracefully_to_fallback() {
        let mut st = CapabilityState::default();
        reduce_capabilities(&mut st, CapabilityEvent::FetchStarted { epoch: 1 });
        reduce_capabilities(
            &mut st,
            CapabilityEvent::FetchFailed {
                epoch: 1,
                code: "METHOD_NOT_FOUND".into(),
                message: "unknown method 'system.capabilities'".into(),
            },
        );
        assert_eq!(st.status, CapabilityDiscoveryStatus::Fallback);
        assert!(st.manifest.is_none());
        assert!(st.has_capability("workflow"));
        assert!(st.has_capability("gitops"));
        assert!(st.supports_method("mr.list"));
        assert_eq!(
            st.driver_options(true),
            vec![
                ("omp-rpc".into(), "omp".into()),
                ("acp".into(), "ACP Agent".into())
            ]
        );
        assert!(st.summary_line().contains("降级模式"));
    }

    #[test]
    fn studio_driver_options_reflect_discovered_drivers_and_custom_drivers() {
        let mut st = CapabilityState::default();
        let mut m = sample_manifest(true, true);
        m.drivers.push(DriverDescriptor {
            id: "custom-agent".into(),
            label: "Custom Agent".into(),
            aliases: vec![],
            available: true,
            binary_path: None,
            capabilities: vec![],
            supports_custom_command: false,
        });
        reduce_capabilities(
            &mut st,
            CapabilityEvent::FetchSucceeded {
                epoch: 1,
                manifest: m,
            },
        );
        let opts = st.studio_driver_options(true);
        assert_eq!(opts[0], ("".into(), "继承".into()));
        assert!(opts.iter().any(|(k, _)| k == "omp-rpc"));
        assert!(opts.iter().any(|(k, _)| k == "acp:claude"));
        assert!(opts.iter().any(|(k, _)| k == "acp:codex"));
        assert!(
            opts.iter()
                .any(|(k, l)| k == "custom-agent" && l == "Custom Agent")
        );
    }
}
