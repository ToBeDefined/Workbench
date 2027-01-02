//! 请求期细粒度依赖句柄：替代整体借用 `Arc<AppState>` 的 RequestPorts 模式。

use crate::AppState;
use crate::ServerConfig;
use crate::auth::AuthManager;
use crate::hub::Hub;
use crate::store::Store;
use crate::supervisor::{LoopCtx, Supervisor};
use crate::workspace::WorkspaceRootsCache;
use std::sync::Arc;
use workstation_application::{
    GitOpsAppService, MobileVerifyAppService, SystemOpsAppService, TemplateAppService,
};

/// 请求期显式注入的服务依赖（clone 成本仅为 Arc 递增）。
///
/// Port 适配器与 RPC 能力模块应优先使用这些细粒度字段，避免整体借用 `AppState`。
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
    /// Mobile 校验服务：RPC mobile.* 不再回退 AppState.app_runtime。
    pub mobile: MobileVerifyAppService,
    /// GitOps 服务：RPC repo.*/gitlab.*/mr.* 不再回退 AppState.app_runtime。
    pub gitops: GitOpsAppService,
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
            mobile: state.app_runtime.mobile.clone(),
            gitops: state.app_runtime.gitops.clone(),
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
    /// 仅接收细粒度句柄；AppState→handles 转换留在 RPC/装配边界。
    pub(crate) fn from_handles(handles: AppHandles) -> Self {
        Self { handles }
    }

    pub(crate) fn service(&self) -> SystemOpsAppService<'_> {
        SystemOpsAppService::new(self)
    }
}
