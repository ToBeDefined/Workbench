//! Per-session caches and async bookkeeping. Feature reducers live in desktop-core.
use super::{PendingGate, RequestTrackers, workflow_studio};
use crate::dpop::DPoPKey;
use crate::editor::DetectedEditor;
use crate::notify::Notifier;
use crate::rpc::{RpcTransport, UdsClient};
use crate::timeline::TimelineRawStore;
use nsh_core::prelude::Signal;
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use workstation_desktop_core::{DirtyScope, EventDedup, should_flush_dirty_window};

/// 宿主路径与探测配置（从 StoreInfra 根字段收拢）。
pub struct HostConfig {
    pub config_dir: PathBuf,
    pub default_socket: String,
    pub detected_editors_override: Option<Vec<DetectedEditor>>,
}

impl HostConfig {
    pub fn new(
        config_dir: PathBuf,
        default_socket: String,
        detected_editors_override: Option<Vec<DetectedEditor>>,
    ) -> Self {
        Self {
            config_dir,
            default_socket,
            detected_editors_override,
        }
    }
}

/// 系统通知端口与事件去重缓存。
pub struct NotifyRuntime {
    pub notifier: Arc<dyn Notifier>,
    pub notified_events: Mutex<EventDedup>,
}

impl NotifyRuntime {
    pub fn new(notifier: Arc<dyn Notifier>) -> Self {
        Self {
            notifier,
            notified_events: Mutex::new(EventDedup::default()),
        }
    }
}

/// 会话级身份与通知袋（DPoP + 系统通知）。
pub struct SessionRuntime {
    pub dpop: Arc<DPoPKey>,
    pub notify: NotifyRuntime,
}

impl SessionRuntime {
    pub fn new(dpop: Arc<DPoPKey>, notifier: Arc<dyn Notifier>) -> Self {
        Self {
            dpop,
            notify: NotifyRuntime::new(notifier),
        }
    }
}

/// 垂直特性运行时聚合袋：从根 StoreInfra 收拢散装 feature bags（DSK-04）。
pub struct FeatureRuntimes {
    pub dirty: DirtyRuntime,
    pub notice: NoticeRuntime,
    pub gates: GatesRuntime,
    pub screenshots: ScreenshotsRuntime,
    pub timeline: TimelineRuntime,
    pub diff: DiffRuntime,
    pub studio: StudioRuntime,
    pub omni: OmniRuntime,
    pub mr: MrRuntime,
    /// 按特性域划分的请求代次跟踪（DSK-06）。
    pub reqs: RequestTrackers,
}

impl FeatureRuntimes {
    /// 启动时初始化 dirty 合并窗口；其余袋取默认值。
    pub fn startup(now_ms: u64) -> Self {
        Self {
            dirty: DirtyRuntime::startup(now_ms),
            notice: NoticeRuntime::default(),
            gates: GatesRuntime::default(),
            screenshots: ScreenshotsRuntime::default(),
            timeline: TimelineRuntime::default(),
            diff: DiffRuntime::default(),
            studio: StudioRuntime::default(),
            omni: OmniRuntime::default(),
            mr: MrRuntime::default(),
            reqs: RequestTrackers::default(),
        }
    }
}

/// 连接/传输运行时：RPC 句柄、本机 UDS、推送通道与引擎 interval 启动标志。
pub struct TransportRuntime {
    pub rpc: Mutex<Option<Arc<dyn RpcTransport>>>,
    pub local_client: Mutex<Option<Arc<UdsClient>>>,
    pub local_socket: Mutex<String>,
    pub push_tx: mpsc::Sender<(String, Value)>,
    pub push_rx: Mutex<mpsc::Receiver<(String, Value)>>,
    pub tagged_push_tx: mpsc::Sender<(u64, String, Value)>,
    pub tagged_push_rx: Mutex<mpsc::Receiver<(u64, String, Value)>>,
    /// 连接代次与推送订阅健康/轮询游标。
    pub push: PushRuntime,
    /// 引擎 tick interval 是否已挂载（防重复 set_interval）。
    pub intervals_started: AtomicBool,
}

impl TransportRuntime {
    pub fn new(
        preset_transport: Option<Arc<dyn RpcTransport>>,
        local_socket: String,
        push_tx: mpsc::Sender<(String, Value)>,
        push_rx: mpsc::Receiver<(String, Value)>,
        tagged_push_tx: mpsc::Sender<(u64, String, Value)>,
        tagged_push_rx: mpsc::Receiver<(u64, String, Value)>,
    ) -> Self {
        Self {
            rpc: Mutex::new(preset_transport),
            local_client: Mutex::new(None),
            local_socket: Mutex::new(local_socket),
            push_tx,
            push_rx: Mutex::new(push_rx),
            tagged_push_tx,
            tagged_push_rx: Mutex::new(tagged_push_rx),
            push: PushRuntime::default(),
            intervals_started: AtomicBool::new(false),
        }
    }
}

#[derive(Default)]
pub struct TimelineRuntime {
    pub raw_events: Mutex<TimelineRawStore>,
    pub open_tools: Mutex<std::collections::HashMap<String, usize>>,
    pub latest_seq: AtomicI64,
    pub fallback_seq: AtomicI64,
    /// Mentions 候选缓存键（task_id|cwd），避免重复拉取。
    pub mention_loaded_key: Mutex<String>,
}

#[derive(Default)]
pub struct DiffRuntime {
    pub loaded_task_id: Mutex<String>,
    pub loaded_paths: Mutex<std::collections::HashSet<String>>,
    pub patch_loaded: AtomicBool,
}

#[derive(Default)]
pub struct StudioRuntime {
    pub history: Mutex<workflow_studio::StudioUndoHistory>,
    pub drag: Mutex<Option<workflow_studio::StudioDragState>>,
    pub autosave_due_ms: AtomicU64,
    pub layout_due_ms: AtomicU64,
    pub local_val_due_ms: AtomicU64,
    pub last_poll_ms: AtomicU64,
    pub last_val_edit_ms: AtomicU64,
    pub last_val_req_ms: AtomicU64,
    pub val_inflight: AtomicBool,
    pub val_dirty: AtomicBool,
    pub doc_epoch: AtomicU64,
    pub tpl_seq: AtomicU64,
    pub rt_seq: AtomicU64,
    pub history_seq: AtomicU64,
}

#[derive(Default)]
pub struct OmniRuntime {
    pub search_due_ms: AtomicU64,
    pub last_sent_query: Mutex<String>,
}

#[derive(Default)]
pub struct ScreenshotsRuntime {
    pub last_request: Mutex<String>,
    pub last_all_request: Mutex<String>,
    pub paths: Mutex<std::collections::HashMap<String, std::path::PathBuf>>,
}

#[derive(Default)]
pub struct GatesRuntime {
    pub pending: Mutex<Option<PendingGate>>,
    pub notes: Mutex<std::collections::HashMap<String, Signal<String>>>,
}

/// 推送合并脏标记与 debounce 窗口（从根 StoreInfra 抽出，避免继续膨胀）。
pub struct DirtyRuntime {
    pub overview: AtomicBool,
    pub mission: AtomicBool,
    pub timeline: AtomicBool,
    pub resources: AtomicBool,
    pub first_ms: AtomicU64,
    pub last_ms: AtomicU64,
}

impl DirtyRuntime {
    /// 启动时标记 overview/mission/timeline 脏，并初始化合并窗口。
    pub fn startup(now_ms: u64) -> Self {
        Self {
            overview: AtomicBool::new(true),
            mission: AtomicBool::new(true),
            timeline: AtomicBool::new(true),
            resources: AtomicBool::new(false),
            first_ms: AtomicU64::new(now_ms),
            last_ms: AtomicU64::new(now_ms),
        }
    }

    pub fn snapshot(&self) -> DirtyScope {
        DirtyScope {
            overview: self.overview.load(Ordering::SeqCst),
            mission: self.mission.load(Ordering::SeqCst),
            timeline: self.timeline.load(Ordering::SeqCst),
            resources: self.resources.load(Ordering::SeqCst),
        }
    }

    /// 标记脏范围，并刷新合并窗口时间戳。
    pub fn mark_scoped(
        &self,
        overview: bool,
        mission: bool,
        timeline: bool,
        resources: bool,
        now_ms: u64,
    ) {
        if !(overview || mission || timeline || resources) {
            return;
        }
        if overview {
            self.overview.store(true, Ordering::SeqCst);
        }
        if mission {
            self.mission.store(true, Ordering::SeqCst);
        }
        if timeline {
            self.timeline.store(true, Ordering::SeqCst);
        }
        if resources {
            self.resources.store(true, Ordering::SeqCst);
        }
        let _ = self
            .first_ms
            .compare_exchange(0, now_ms, Ordering::SeqCst, Ordering::SeqCst);
        self.last_ms.store(now_ms, Ordering::SeqCst);
    }

    /// 若合并窗口到期则清空 first_ms，并原子取出当前脏位（调用方负责刷新）。
    pub fn take_ready(&self, now_ms: u64) -> Option<DirtyScope> {
        let scope = self.snapshot();
        if !scope.any() {
            return None;
        }
        let first = self.first_ms.load(Ordering::SeqCst);
        let last = self.last_ms.load(Ordering::SeqCst);
        if !should_flush_dirty_window(now_ms, first, last) {
            return None;
        }
        self.first_ms.store(0, Ordering::SeqCst);
        Some(DirtyScope {
            overview: self.overview.swap(false, Ordering::SeqCst),
            mission: self.mission.swap(false, Ordering::SeqCst),
            timeline: self.timeline.swap(false, Ordering::SeqCst),
            resources: self.resources.swap(false, Ordering::SeqCst),
        })
    }
}

/// 连接代次、推送订阅健康与 fallback 轮询游标。
pub struct PushRuntime {
    pub conn_epoch: AtomicU64,
    pub transport_gen: AtomicU64,
    pub domain_sub_epoch: AtomicU64,
    pub domain_push_active_epoch: AtomicU64,
    pub hub_push_active_epoch: AtomicU64,
    pub stream_sub_keys: Mutex<HashSet<String>>,
    pub last_poll_ms: AtomicU64,
    pub last_seen_seq: Arc<Mutex<i64>>,
}

impl Default for PushRuntime {
    fn default() -> Self {
        Self {
            conn_epoch: AtomicU64::new(1),
            transport_gen: AtomicU64::new(1),
            domain_sub_epoch: AtomicU64::new(0),
            domain_push_active_epoch: AtomicU64::new(0),
            hub_push_active_epoch: AtomicU64::new(0),
            stream_sub_keys: Mutex::new(HashSet::new()),
            last_poll_ms: AtomicU64::new(0),
            last_seen_seq: Arc::new(Mutex::new(0)),
        }
    }
}

impl PushRuntime {
    pub fn reset_health(&self) {
        self.domain_push_active_epoch.store(0, Ordering::SeqCst);
        self.hub_push_active_epoch.store(0, Ordering::SeqCst);
    }

    pub fn streams_healthy(&self) -> bool {
        let epoch = self.conn_epoch.load(Ordering::SeqCst);
        epoch > 0
            && self.domain_push_active_epoch.load(Ordering::SeqCst) == epoch
            && self.hub_push_active_epoch.load(Ordering::SeqCst) == epoch
    }
}

/// Toast / 连接提示等短暂通知运行时。
#[derive(Default)]
pub struct NoticeRuntime {
    pub pending_connect: AtomicBool,
    pub toast_expire_ms: AtomicU64,
}

/// Code-host（GitLab MR / GitHub PR）轮询游标。
#[derive(Default)]
pub struct MrRuntime {
    pub last_poll_ms: AtomicU64,
}

impl MrRuntime {
    /// 记录最近一次 checks 轮询时刻。
    pub fn mark_polled(&self, now_ms: u64) {
        self.last_poll_ms.store(now_ms, Ordering::SeqCst);
    }

    /// 读取最近一次 checks 轮询时刻。
    pub fn polled_at_ms(&self) -> u64 {
        self.last_poll_ms.load(Ordering::SeqCst)
    }
}

impl TimelineRuntime {
    pub(super) fn reset(&self) {
        self.latest_seq.store(0, Ordering::SeqCst);
        self.fallback_seq.store(0, Ordering::SeqCst);
        self.raw_events.lock().unwrap().clear();
        self.open_tools.lock().unwrap().clear();
        self.mention_loaded_key.lock().unwrap().clear();
    }
}

impl DiffRuntime {
    pub(super) fn reset(&self) {
        self.loaded_task_id.lock().unwrap().clear();
        self.loaded_paths.lock().unwrap().clear();
        self.patch_loaded.store(false, Ordering::SeqCst);
    }
}

impl StudioRuntime {
    pub(super) fn schedule_validation(&self, now: u64) {
        self.local_val_due_ms.store(now + 250, Ordering::SeqCst);
        self.doc_epoch.fetch_add(1, Ordering::SeqCst);
        self.val_dirty.store(true, Ordering::SeqCst);
        self.last_val_edit_ms.store(now, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use workstation_desktop_core::{COALESCE_DEBOUNCE_MS, COALESCE_MAX_WINDOW_MS};

    #[test]
    fn timeline_reset_clears_both_cursors_and_only_its_own_session() {
        let first = TimelineRuntime::default();
        let second = TimelineRuntime::default();
        for timeline in [&first, &second] {
            timeline.latest_seq.store(30, Ordering::SeqCst);
            timeline.fallback_seq.store(9, Ordering::SeqCst);
            timeline
                .raw_events
                .lock()
                .unwrap()
                .insert_batch([serde_json::json!({"seq": 30})]);
            timeline.open_tools.lock().unwrap().insert("tool".into(), 0);
            *timeline.mention_loaded_key.lock().unwrap() = "t1|/repo".into();
        }
        first.reset();
        assert_eq!(first.latest_seq.load(Ordering::SeqCst), 0);
        assert_eq!(first.fallback_seq.load(Ordering::SeqCst), 0);
        assert!(first.raw_events.lock().unwrap().is_empty());
        assert!(first.open_tools.lock().unwrap().is_empty());
        assert!(first.mention_loaded_key.lock().unwrap().is_empty());
        assert_eq!(second.latest_seq.load(Ordering::SeqCst), 30);
        assert_eq!(second.raw_events.lock().unwrap().len(), 1);
        assert_eq!(
            second.mention_loaded_key.lock().unwrap().as_str(),
            "t1|/repo"
        );
    }

    #[test]
    fn each_edit_advances_generation_and_reschedules_validation() {
        let runtime = StudioRuntime::default();
        runtime.schedule_validation(10);
        runtime.schedule_validation(20);
        assert_eq!(runtime.doc_epoch.load(Ordering::SeqCst), 2);
        assert_eq!(runtime.local_val_due_ms.load(Ordering::SeqCst), 270);
        assert_eq!(runtime.last_val_edit_ms.load(Ordering::SeqCst), 20);
        assert!(runtime.val_dirty.load(Ordering::SeqCst));
    }

    #[test]
    fn dirty_runtime_marks_and_takes_ready_after_debounce() {
        let dirty = DirtyRuntime::startup(1_000);
        assert!(dirty.snapshot().any());
        assert!(dirty.take_ready(1_000).is_none());

        // startup 已标 overview/mission/timeline；补标 resources 后一起冲刷。
        dirty.mark_scoped(false, false, false, true, 1_100);
        let ready = dirty
            .take_ready(1_100 + COALESCE_DEBOUNCE_MS)
            .expect("debounce 后应冲刷");
        assert!(ready.overview && ready.mission && ready.timeline && ready.resources);
        assert!(!dirty.snapshot().any());
        assert_eq!(dirty.first_ms.load(Ordering::SeqCst), 0);

        dirty.mark_scoped(false, true, false, false, 2_000);
        assert!(
            dirty
                .take_ready(2_000 + COALESCE_MAX_WINDOW_MS)
                .expect("max window 后应冲刷")
                .mission
        );
    }

    #[test]
    fn push_runtime_health_tracks_conn_epoch() {
        let push = PushRuntime::default();
        assert!(!push.streams_healthy());
        let epoch = push.conn_epoch.load(Ordering::SeqCst);
        push.domain_push_active_epoch.store(epoch, Ordering::SeqCst);
        push.hub_push_active_epoch.store(epoch, Ordering::SeqCst);
        assert!(push.streams_healthy());
        push.reset_health();
        assert!(!push.streams_healthy());
    }
}
