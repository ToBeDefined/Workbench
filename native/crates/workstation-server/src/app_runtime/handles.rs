//! 请求期细粒度依赖句柄：替代整体借用 `Arc<AppState>` 的 RequestPorts 模式。

use crate::AppState;
use crate::ServerConfig;
use crate::auth::AuthManager;
use crate::hub::Hub;
use crate::store::Store;
use crate::supervisor::{LoopCtx, Supervisor};
use crate::workspace::WorkspaceRootsCache;
use std::sync::Arc;
use workstation_application::{SystemOpsAppService, TemplateAppService};

/// 请求期显式注入的服务依赖（clone 成本仅为 Arc 递增）。
///
/// Port 适配器应优先使用这些细粒度字段，避免整体借用 `AppState`。
#[derive(Clone)]
pub(crate) struct AppHandles {
    pub store: Store,
    pub hub: Arc<Hub>,
    pub supervisor: Arc<Supervisor>,
    pub config: ServerConfig,
    /// 鉴权句柄：token/step-up 等路径直接使用。
    pub auth: Arc<AuthManager>,
    /// 工作区根缓存：池导入/校验/launch 等路径直接使用。
    pub roots: Arc<WorkspaceRootsCache>,
    pub started_at: i64,
    pub templates: Arc<TemplateAppService>,
    /// 工作流图服务：mutate/apply/rollback 直接注入。
    pub graph: super::GraphService,
}

impl AppHandles {
    pub(crate) fn from_state(state: &Arc<AppState>) -> Self {
        Self {
            store: state.store.clone(),
            hub: state.hub.clone(),
            supervisor: state.supervisor.clone(),
            config: state.config.clone(),
            auth: state.auth.clone(),
            roots: state.workspace_roots_cache.clone(),
            started_at: state.started_at,
            templates: state.app_runtime.templates.clone(),
            graph: state.app_runtime.graph.clone(),
        }
    }

    /// 构造循环/生命周期热路径依赖（不含 AppState）。
    pub(crate) fn loop_ctx(&self) -> LoopCtx {
        LoopCtx {
            store: self.store.clone(),
            hub: self.hub.clone(),
            supervisor: self.supervisor.clone(),
            config: self.config.clone(),
        }
    }
}

/// System 操作端口适配器：显式注入 store/hub/auth/config 等依赖。
pub(crate) struct ServerSystemOpsPort {
    pub(crate) handles: AppHandles,
}

impl ServerSystemOpsPort {
    pub(crate) fn from_state(state: &Arc<AppState>) -> Self {
        Self {
            handles: AppHandles::from_state(state),
        }
    }

    pub(crate) fn service(&self) -> SystemOpsAppService<'_> {
        SystemOpsAppService::new(self)
    }
}
