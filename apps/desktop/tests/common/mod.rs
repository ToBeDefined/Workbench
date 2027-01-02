#![allow(dead_code)]

use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use workstation_desktop::notify::Notifier;
use workstation_desktop::rpc::RpcTransport;
use workstation_desktop::state::{DesktopPaths, Store};

static NEXT_TEST_DIR_ID: AtomicU64 = AtomicU64::new(1);

/// Isolated per-test config/DPoP directory and default socket path.
/// Automatically removes its temporary directory on drop.
pub struct TestPathsGuard {
    dir: PathBuf,
    socket_path: String,
    socket_override: Option<String>,
}

impl TestPathsGuard {
    pub fn new(tag: &str) -> Self {
        let seq = NEXT_TEST_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "workstation-desktop-test-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let socket_path = dir.join("workstation.sock").to_string_lossy().to_string();
        Self {
            dir,
            socket_path,
            socket_override: None,
        }
    }

    pub fn with_socket(mut self, socket_path: impl Into<String>) -> Self {
        let s = socket_path.into();
        self.socket_path = s.clone();
        self.socket_override = Some(s);
        self
    }

    pub fn with_socket_override(mut self, socket_path: impl Into<String>) -> Self {
        self.socket_override = Some(socket_path.into());
        self
    }

    pub fn config_dir(&self) -> &Path {
        &self.dir
    }

    pub fn socket_path(&self) -> &str {
        &self.socket_path
    }

    pub fn paths(&self) -> DesktopPaths {
        let p = DesktopPaths::new(self.dir.clone(), self.socket_path.clone());
        if let Some(ref ov) = self.socket_override {
            p.with_socket_override(ov.clone())
        } else {
            p
        }
    }

    pub fn store(&self) -> Store {
        Store::from_paths(self.paths())
    }

    pub fn store_with_transport(&self, transport: Arc<dyn RpcTransport>) -> Store {
        Store::with_transport_and_paths(transport, self.paths())
    }

    pub fn store_with_transport_and_notifier(
        &self,
        transport: Arc<dyn RpcTransport>,
        notifier: Arc<dyn Notifier>,
    ) -> Store {
        Store::with_transport_notifier_and_paths(transport, notifier, self.paths())
    }
}

impl Drop for TestPathsGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

static MOUNT_LOCK: Mutex<()> = Mutex::new(());
static PENDING_FIXTURE: Mutex<Option<Box<dyn Any + Send>>> = Mutex::new(None);

/// RAII guard that serializes only the brief `Headless::start` + `first_render`
/// handoff into the `nsh-engine` thread, clearing any unconsumed fixture on drop.
pub struct FixtureScope {
    _lock: MutexGuard<'static, ()>,
}

impl Drop for FixtureScope {
    fn drop(&mut self) {
        if let Ok(mut slot) = PENDING_FIXTURE.lock() {
            *slot = None;
        }
    }
}

/// Bind a fixture value for the next `#[component]` root mounted by `Headless::start`.
/// Drop the returned `FixtureScope` immediately after `app.first_render()` so the rest
/// of the test runs concurrently with other tests.
pub fn bind_fixture<T: Send + 'static>(value: T) -> FixtureScope {
    let lock = MOUNT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    *PENDING_FIXTURE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(value));
    FixtureScope { _lock: lock }
}

/// Start `Headless` with a scoped per-test fixture, run `first_render()` so the root
/// component consumes the fixture, and immediately release the mount handoff lock.
pub fn start_with_fixture<T: Send + 'static>(config: EngineConfig, value: T) -> Headless {
    let _scope = bind_fixture(value);
    let mut app = Headless::start(config).expect("start Headless");
    app.first_render().expect("first render");
    app
}

/// Take the fixture bound for the current root mount inside a `#[component]` function.
pub fn take_fixture<T: Send + 'static>() -> T {
    let boxed = PENDING_FIXTURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .expect("no test fixture bound via common::bind_fixture or common::start_with_fixture");
    *boxed
        .downcast::<T>()
        .expect("test fixture type mismatch in common::take_fixture")
}
