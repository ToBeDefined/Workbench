//! 请求期细粒度依赖句柄：替代整体借用 `Arc<AppState>` 的 RequestPorts 模式。

use crate::AppState;
use crate::ServerConfig;
use crate::auth::AuthManager;
use crate::hub::Hub;
use crate::store::Store;
use crate::supervisor::Supervisor;
use crate::workspace::WorkspaceRootsCache;
use std::sync::Arc;
use workstation_application::{SystemOpsAppService, TemplateAppService};

/// 请求期显式注入的服务依赖（clone 成本仅为 Arc 递增）。
///
/// Port 适配器应优先使用这些细粒度字段；`app` 仅为尚未迁出的
/// supervisor / read_model / launch 签名提供过渡桥，后续批次删除。
#[derive(Clone)]
pub(crate) struct AppHandles {
    pub store: Store,
    pub hub: Arc<Hub>,
    pub supervisor: Arc<Supervisor>,
    pub config: ServerConfig,
    /// 供后续 token/鉴权 Port 去 AppState 化；当前仍多经 `app` 桥接。
    #[allow(dead_code)]
    pub auth: Arc<AuthManager>,
    /// 供后续 workspace 解析去 AppState 化；当前仍多经 `app` 桥接。
    #[allow(dead_code)]
    pub roots: Arc<WorkspaceRootsCache>,
    pub started_at: i64,
    pub templates: Arc<TemplateAppService>,
    /// 过渡桥：仅转发到仍接收 `Arc<AppState>` 的存量 API。
    pub(crate) app: Arc<AppState>,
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
            app: Arc::clone(state),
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
