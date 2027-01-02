use super::{ConnAuth, gitops, mobile, system, task, workflow};
use crate::app_runtime::AppHandles;
use crate::types::{RpcError, RpcResult};
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

#[cfg(test)]
use crate::AppState;
#[cfg(test)]
use std::sync::Arc;

pub struct RpcContext<'a> {
    /// 请求期细粒度句柄：在 invoke/dispatch 边界一次性构造，能力模块勿再回退 AppState。
    pub(crate) handles: AppHandles,
    pub auth: &'a ConnAuth,
}

impl<'a> RpcContext<'a> {
    /// 生产分发边界：直接注入已构造的 AppHandles。
    pub(crate) fn from_handles(handles: AppHandles, auth: &'a ConnAuth) -> Self {
        Self { handles, auth }
    }

    /// 测试边界：从装配根派生 handles。
    #[cfg(test)]
    pub(crate) fn new(state: &Arc<AppState>, auth: &'a ConnAuth) -> Self {
        Self::from_handles(AppHandles::from_state(state), auth)
    }
}

#[cfg(test)]
pub(crate) fn local_test_auth() -> ConnAuth {
    ConnAuth {
        scopes: vec!["local:all".into(), "local:control".into()],
        full: true,
        principal: "test-local-uds".into(),
        peer: "uds".into(),
    }
}

#[cfg(test)]
pub(crate) fn remote_test_auth(scopes: &[&str]) -> ConnAuth {
    ConnAuth {
        scopes: scopes.iter().map(|s| (*s).to_string()).collect(),
        full: false,
        principal: "test-remote".into(),
        peer: "ws:127.0.0.1".into(),
    }
}

#[cfg(test)]
pub(super) async fn dispatch_local(
    module: &dyn RpcCapabilityModule,
    state: &Arc<AppState>,
    method: &str,
    params: Value,
) -> RpcResult<Value> {
    let auth = local_test_auth();
    let ctx = RpcContext::new(state, &auth);
    module.dispatch(&ctx, method, params).await
}

#[cfg(test)]
pub(super) async fn dispatch_remote(
    module: &dyn RpcCapabilityModule,
    state: &Arc<AppState>,
    scopes: &[&str],
    method: &str,
    params: Value,
) -> RpcResult<Value> {
    let auth = remote_test_auth(scopes);
    let ctx = RpcContext::new(state, &auth);
    module.dispatch(&ctx, method, params).await
}

#[cfg(test)]
pub(super) fn assert_rpc_err(err: &RpcError, expected_code: &str, expected_reason: Option<&str>) {
    assert_eq!(
        err.code, expected_code,
        "unexpected RpcError code: got {:?} (message: {})",
        err.code, err.message
    );
    if let Some(reason) = expected_reason {
        assert_eq!(
            err.reason_code.as_deref(),
            Some(reason),
            "unexpected RpcError reason_code for {} (message: {})",
            err.code,
            err.message
        );
    }
}

#[cfg(test)]
pub(super) async fn assert_missing_scopes_rejected(
    module: &dyn RpcCapabilityModule,
    state: &Arc<AppState>,
    cases: &[(&str, Value, &[&str])],
) {
    for (method, params, insufficient_scopes) in cases {
        let err = dispatch_remote(module, state, insufficient_scopes, method, params.clone())
            .await
            .unwrap_err();
        assert_eq!(
            err.code, "POLICY_DENIED",
            "expected POLICY_DENIED for '{}' with scopes {:?}, got {} ({})",
            method, insufficient_scopes, err.code, err.message
        );
    }
}

pub type RpcFuture<'a> = Pin<Box<dyn Future<Output = RpcResult<Value>> + Send + 'a>>;

/// Extensible backend RPC capability module.
/// New capability domains can be registered in `RpcRouter` without adding arms to a monolithic `match`.
pub trait RpcCapabilityModule: Send + Sync {
    /// Stable identifier of this capability module (e.g. `"system"`, `"workflow"`, `"mobile"`).
    fn id(&self) -> &'static str;

    /// Human-readable display name of this capability module.
    fn display_name(&self) -> &'static str {
        self.id()
    }

    /// Short description of this capability module.
    fn description(&self) -> &'static str {
        ""
    }

    /// Auth scopes required by methods within this capability module.
    fn required_scopes(&self) -> &'static [&'static str] {
        &[]
    }

    /// RPC method names handled by this capability module.
    fn methods(&self) -> &'static [&'static str];

    /// Dispatches an RPC method owned by this capability module.
    fn dispatch<'a>(
        &'a self,
        ctx: &'a RpcContext<'a>,
        method: &'a str,
        params: Value,
    ) -> RpcFuture<'a>;
}

pub struct RpcRouter {
    modules: Vec<&'static dyn RpcCapabilityModule>,
    routes: HashMap<&'static str, &'static dyn RpcCapabilityModule>,
}

impl Default for RpcRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl RpcRouter {
    pub fn new() -> Self {
        Self {
            modules: Vec::new(),
            routes: HashMap::new(),
        }
    }

    pub fn with_builtins() -> Self {
        let mut router = Self::new();
        router.register(&system::SYSTEM_CAPABILITY);
        router.register(&task::TASK_CAPABILITY);
        router.register(&workflow::WORKFLOW_CAPABILITY);
        router.register(&mobile::MOBILE_CAPABILITY);
        router.register(&gitops::GITOPS_CAPABILITY);
        router
    }

    pub fn default_router() -> &'static Self {
        static ROUTER: OnceLock<RpcRouter> = OnceLock::new();
        ROUTER.get_or_init(Self::with_builtins)
    }

    pub fn register(&mut self, module: &'static dyn RpcCapabilityModule) {
        self.modules.push(module);
        for &method in module.methods() {
            let prev = self.routes.insert(method, module);
            assert!(
                prev.is_none(),
                "duplicate RPC method registration for '{}' in module '{}'",
                method,
                module.id()
            );
        }
    }

    pub fn registered_capabilities(&self) -> Vec<&'static str> {
        self.modules.iter().map(|m| m.id()).collect()
    }

    pub fn capability_descriptors(&self) -> Vec<workstation_protocol::CapabilityDescriptor> {
        self.modules
            .iter()
            .map(|m| workstation_protocol::CapabilityDescriptor {
                id: m.id().to_string(),
                name: m.display_name().to_string(),
                description: m.description().to_string(),
                methods: m.methods().iter().map(|s| (*s).to_string()).collect(),
                required_scopes: m
                    .required_scopes()
                    .iter()
                    .map(|s| (*s).to_string())
                    .collect(),
            })
            .collect()
    }

    pub fn supports(&self, method: &str) -> bool {
        self.routes.contains_key(method)
    }

    /// 分发仅面向 crate 内会话/桥接；对外测试入口走 `invoke_method(&AppState, …)`。
    pub(crate) async fn dispatch(
        &self,
        handles: &AppHandles,
        method: &str,
        params: Value,
        auth: &ConnAuth,
    ) -> RpcResult<Value> {
        if let Some(module) = self.routes.get(method) {
            // 分发边界只吃 AppHandles；能力模块勿再借用 AppState。
            let ctx = RpcContext::from_handles(handles.clone(), auth);
            module.dispatch(&ctx, method, params).await
        } else {
            Err(
                RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                    .with_reason("method_not_found"),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_router_registers_all_capabilities_without_conflicts() {
        let router = RpcRouter::default_router();
        assert_eq!(
            router.registered_capabilities(),
            vec!["system", "task", "workflow", "mobile", "gitops"]
        );
        for m in [
            "system.health",
            "system.capabilities",
            "server.info",
            "workstation.launch",
            "task.list",
            "gate.resolve",
            "context.events",
            "events.history",
            "auth.createToken",
            "tools.exec",
            "workflow.applySpec",
            "workflow.mutate",
            "workflow.diff",
            "mobile.verify",
            "repo.diff",
            "repo.branchInfo",
            "repo.commit",
            "repo.push",
            "github.createDraftPr",
            "gitlab.listMrs",
            "mr.list",
        ] {
            assert!(router.supports(m), "expected router to support {m}");
        }
        assert!(!router.supports("nonexistent.method"));
    }

    #[test]
    fn capability_descriptors_include_metadata_methods_and_scopes() {
        let router = RpcRouter::default_router();
        let descs = router.capability_descriptors();
        assert_eq!(descs.len(), 5);

        let sys = descs.iter().find(|c| c.id == "system").expect("system");
        assert!(!sys.name.is_empty());
        assert!(!sys.description.is_empty());
        assert!(sys.methods.iter().any(|m| m == "system.capabilities"));
        assert!(sys.methods.iter().any(|m| m == "system.schemas"));
        assert!(sys.required_scopes.iter().any(|s| s == "local:read"));

        let wf = descs.iter().find(|c| c.id == "workflow").expect("workflow");
        assert!(wf.methods.iter().any(|m| m == "workflow.applySpec"));
        assert!(wf.required_scopes.iter().any(|s| s == "task:submit"));
    }
}
