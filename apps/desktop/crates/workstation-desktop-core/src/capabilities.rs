use workstation_protocol::{CapabilityManifest, DriverDescriptor};

/// Three-state desktop connection lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectionState {
    #[default]
    Connecting,
    Connected,
    Disconnected,
}

/// Centralized desktop feature identifiers mapped to required backend capability modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DesktopFeature {
    WorkflowStudio,
    Mr,
    Code,
    MobileVerify,
    MobileLaunch,
    MobileNode,
    GitopsDeliver,
}

impl DesktopFeature {
    pub fn required_capability(self) -> &'static str {
        match self {
            Self::WorkflowStudio => "workflow",
            Self::Mr | Self::Code | Self::GitopsDeliver => "gitops",
            Self::MobileVerify | Self::MobileLaunch | Self::MobileNode => "mobile",
        }
    }

    pub fn title_zh(self) -> &'static str {
        match self {
            Self::WorkflowStudio => "工作流编排（Workflow Studio）",
            Self::Mr => "GitLab MR 评审",
            Self::Code => "代码仓库浏览",
            Self::MobileVerify => "移动端验证",
            Self::MobileLaunch => "移动端构建与 UI 验证",
            Self::MobileNode => "移动端验证节点",
            Self::GitopsDeliver => "提交与 Draft PR/MR 交付",
        }
    }

    pub fn unavailable_description_zh(self) -> &'static str {
        match self {
            Self::WorkflowStudio => "当前连接的服务端未启用工作流编排模块，无法加载或编辑工作流。",
            Self::Mr => "当前连接的服务端未启用 GitOps 模块，无法加载 GitLab MR 列表与评审详情。",
            Self::Code => "当前连接的服务端未启用 GitOps 模块，无法浏览仓库目录与文件内容。",
            Self::MobileVerify | Self::MobileLaunch | Self::MobileNode => {
                "当前连接的服务端未启用移动端验证模块，无法运行设备验证或添加移动端节点。"
            }
            Self::GitopsDeliver => "当前连接的服务端未启用 GitOps 模块，无法创建 Draft PR/MR。",
        }
    }
}

/// Typed driver selector option preserving readiness metadata for UI controls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverOption {
    pub value: String,
    pub label: String,
    pub available: bool,
    pub unavailable_reason: Option<String>,
}

impl DriverOption {
    pub fn available(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            available: true,
            unavailable_reason: None,
        }
    }

    pub fn unavailable(
        value: impl Into<String>,
        label: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            available: false,
            unavailable_reason: Some(reason.into()),
        }
    }
}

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

    /// Returns true if the given desktop feature is supported by the active backend capabilities.
    /// Preserves optimistic fallback during `Unknown`, `Loading`, and `Fallback`.
    pub fn supports_feature(&self, feature: DesktopFeature) -> bool {
        self.has_capability(feature.required_capability())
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

    /// Builds typed driver pill options for standard task launch / capsule handoff selectors.
    /// Falls back cleanly to built-in defaults when disconnected or connected to an older server.
    pub fn driver_options(&self, compact: bool) -> Vec<DriverOption> {
        let discovered = self.discovered_drivers();
        if discovered.is_empty() {
            return if compact {
                vec![
                    DriverOption::available("omp-rpc", "omp"),
                    DriverOption::available("acp", "ACP Agent"),
                ]
            } else {
                vec![
                    DriverOption::available("omp-rpc", "omp（主力）"),
                    DriverOption::available("acp", "ACP 协议 Agent"),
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
                if d.available {
                    DriverOption::available(d.id.clone(), base)
                } else {
                    DriverOption::unavailable(
                        d.id.clone(),
                        format!("{base} (未就绪)"),
                        format!("{base} 驱动未就绪，请前往「连接与设置」检查运行环境"),
                    )
                }
            })
            .collect()
    }

    /// Builds typed driver pill options for Workflow Studio node inspector and launch modal.
    /// Includes quick ACP presets when the server advertises an `"acp"` driver with custom command support.
    pub fn studio_driver_options(&self, include_inherit: bool) -> Vec<DriverOption> {
        let mut out = Vec::new();
        if include_inherit {
            out.push(DriverOption::available("", "继承"));
        }
        let discovered = self.discovered_drivers();
        if discovered.is_empty() {
            out.push(DriverOption::available("omp-rpc", "omp"));
            if include_inherit {
                out.push(DriverOption::available("acp:claude", "Claude"));
                out.push(DriverOption::available("acp:codex", "Codex"));
            } else {
                out.push(DriverOption::available("acp:claude", "Claude ACP"));
                out.push(DriverOption::available("acp:codex", "Codex ACP"));
            }
            return out;
        }

        for d in discovered {
            if d.id == "acp" && d.supports_custom_command {
                let presets = if include_inherit {
                    [("acp:claude", "Claude"), ("acp:codex", "Codex")]
                } else {
                    [("acp:claude", "Claude ACP"), ("acp:codex", "Codex ACP")]
                };
                for (val, lbl) in presets {
                    if d.available {
                        out.push(DriverOption::available(val, lbl));
                    } else {
                        out.push(DriverOption::unavailable(
                            val,
                            format!("{lbl} (未就绪)"),
                            format!("{lbl} 驱动未就绪，请前往「连接与设置」检查运行环境"),
                        ));
                    }
                }
            } else {
                let base = compact_driver_label(d);
                if d.available {
                    out.push(DriverOption::available(d.id.clone(), base));
                } else {
                    out.push(DriverOption::unavailable(
                        d.id.clone(),
                        format!("{base} (未就绪)"),
                        format!("{base} 驱动未就绪，请前往「连接与设置」检查运行环境"),
                    ));
                }
            }
        }
        out
    }

    /// Ensures the selected driver value remains on an available option when possible.
    /// If `current` matches an unavailable option, falls back to the first available option.
    pub fn resolve_selected_driver(&self, current: &str, options: &[DriverOption]) -> String {
        if let Some(matched) = options.iter().find(|o| o.value == current) {
            if matched.available {
                return current.to_string();
            }
            if let Some(first_ok) = options.iter().find(|o| o.available) {
                return first_ok.value.clone();
            }
        }
        current.to_string()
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
        assert_eq!(opts[0].value, "omp-rpc");
        assert!(!opts[0].available);
        assert!(opts[0].label.contains("未就绪"));
        assert!(opts[0].unavailable_reason.is_some());
        assert_eq!(opts[1].value, "acp");
        assert!(opts[1].available);
        assert!(!opts[1].label.contains("未就绪"));
        assert_eq!(st.resolve_selected_driver("omp-rpc", &opts), "acp");
        assert!(st.summary_line().contains("2 个能力模块"));

        // Connection reset bumps epoch and restores optimistic fallback
        reduce_capabilities(&mut st, CapabilityEvent::ConnectionReset { epoch: 3 });
        assert_eq!(st.status, CapabilityDiscoveryStatus::Unknown);
        assert!(st.has_capability("gitops"));
        assert!(st.supports_feature(DesktopFeature::GitopsDeliver));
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
        assert!(st.supports_feature(DesktopFeature::WorkflowStudio));
        assert!(st.supports_feature(DesktopFeature::Mr));
        assert!(st.supports_feature(DesktopFeature::Code));
        assert!(st.supports_feature(DesktopFeature::MobileVerify));
        assert!(st.supports_method("mr.list"));
        assert_eq!(
            st.driver_options(true),
            vec![
                DriverOption::available("omp-rpc", "omp"),
                DriverOption::available("acp", "ACP Agent"),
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
        assert_eq!(opts[0], DriverOption::available("", "继承"));
        assert!(opts.iter().any(|o| o.value == "omp-rpc" && o.available));
        assert!(opts.iter().any(|o| o.value == "acp:claude" && o.available));
        assert!(opts.iter().any(|o| o.value == "acp:codex" && o.available));
        assert!(
            opts.iter()
                .any(|o| o.value == "custom-agent" && o.label == "Custom Agent" && o.available)
        );
    }

    #[test]
    fn desktop_feature_policy_maps_all_seven_features_to_backend_modules() {
        assert_eq!(
            DesktopFeature::WorkflowStudio.required_capability(),
            "workflow"
        );
        assert_eq!(DesktopFeature::Mr.required_capability(), "gitops");
        assert_eq!(DesktopFeature::Code.required_capability(), "gitops");
        assert_eq!(
            DesktopFeature::GitopsDeliver.required_capability(),
            "gitops"
        );
        assert_eq!(DesktopFeature::MobileVerify.required_capability(), "mobile");
        assert_eq!(DesktopFeature::MobileLaunch.required_capability(), "mobile");
        assert_eq!(DesktopFeature::MobileNode.required_capability(), "mobile");

        let mut st = CapabilityState::default();
        // Ready manifest with only `workflow` (no `gitops`, no `mobile`)
        reduce_capabilities(
            &mut st,
            CapabilityEvent::FetchSucceeded {
                epoch: 1,
                manifest: sample_manifest(false, true),
            },
        );
        assert!(st.supports_feature(DesktopFeature::WorkflowStudio));
        assert!(!st.supports_feature(DesktopFeature::Mr));
        assert!(!st.supports_feature(DesktopFeature::Code));
        assert!(!st.supports_feature(DesktopFeature::GitopsDeliver));
        assert!(!st.supports_feature(DesktopFeature::MobileVerify));
        assert!(!st.supports_feature(DesktopFeature::MobileLaunch));
        assert!(!st.supports_feature(DesktopFeature::MobileNode));
    }

    #[test]
    fn desktop_feature_copy_and_connection_state_default_are_non_empty() {
        assert_eq!(ConnectionState::default(), ConnectionState::Connecting);
        for feature in [
            DesktopFeature::WorkflowStudio,
            DesktopFeature::Mr,
            DesktopFeature::Code,
            DesktopFeature::MobileVerify,
            DesktopFeature::MobileLaunch,
            DesktopFeature::MobileNode,
            DesktopFeature::GitopsDeliver,
        ] {
            assert!(!feature.title_zh().is_empty());
            assert!(!feature.unavailable_description_zh().is_empty());
        }
    }

    #[test]
    fn studio_driver_options_and_resolve_selected_driver_cover_unavailable_and_fallback_paths() {
        let empty_st = CapabilityState::default();
        let fallback_no_inherit = empty_st.studio_driver_options(false);
        assert_eq!(
            fallback_no_inherit,
            vec![
                DriverOption::available("omp-rpc", "omp"),
                DriverOption::available("acp:claude", "Claude ACP"),
                DriverOption::available("acp:codex", "Codex ACP"),
            ]
        );
        let fallback_inherit = empty_st.studio_driver_options(true);
        assert_eq!(fallback_inherit[0], DriverOption::available("", "继承"));

        let mut st = CapabilityState::default();
        let mut manifest = sample_manifest(true, false);
        manifest.drivers[1].available = false;
        reduce_capabilities(
            &mut st,
            CapabilityEvent::FetchSucceeded { epoch: 1, manifest },
        );
        let unready = st.studio_driver_options(false);
        assert!(
            unready
                .iter()
                .all(|o| !o.available && o.unavailable_reason.is_some())
        );
        assert!(
            unready
                .iter()
                .any(|o| o.value == "acp:claude" && o.label.contains("未就绪"))
        );
        assert!(
            unready
                .iter()
                .any(|o| o.value == "omp-rpc" && o.label.contains("未就绪"))
        );

        // When all options are unavailable, resolve_selected_driver preserves current.
        assert_eq!(st.resolve_selected_driver("omp-rpc", &unready), "omp-rpc");
        // Unknown driver value is preserved as-is.
        assert_eq!(st.resolve_selected_driver("custom", &unready), "custom");
        // Already available driver stays selected.
        let mixed = vec![
            DriverOption::unavailable("omp-rpc", "omp (未就绪)", "missing"),
            DriverOption::available("acp", "ACP Agent"),
        ];
        assert_eq!(st.resolve_selected_driver("acp", &mixed), "acp");
        assert_eq!(st.resolve_selected_driver("omp-rpc", &mixed), "acp");
    }
}
