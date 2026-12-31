use super::{ConnAuth, gitops, mobile, system, task, workflow};
use crate::AppState;
use crate::types::{RpcError, RpcResult};
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

pub struct RpcContext<'a> {
    pub state: &'a Arc<AppState>,
    pub auth: &'a ConnAuth,
}

pub type RpcFuture<'a> = Pin<Box<dyn Future<Output = RpcResult<Value>> + Send + 'a>>;

/// Extensible backend RPC capability module.
/// New capability domains can be registered in `RpcRouter` without adding arms to a monolithic `match`.
pub trait RpcCapabilityModule: Send + Sync {
    /// Stable identifier of this capability module (e.g. `"system"`, `"workflow"`, `"mobile"`).
    fn id(&self) -> &'static str;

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

    pub fn supports(&self, method: &str) -> bool {
        self.routes.contains_key(method)
    }

    pub async fn dispatch(
        &self,
        state: &Arc<AppState>,
        method: &str,
        params: Value,
        auth: &ConnAuth,
    ) -> RpcResult<Value> {
        if let Some(module) = self.routes.get(method) {
            let ctx = RpcContext { state, auth };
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
}
