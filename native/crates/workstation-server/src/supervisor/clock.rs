use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;
use std::time::Duration;

pub type SleepFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Injectable time and sleep seam for `Supervisor` and `workflow`.
/// Production uses `SystemClock` (wall-clock `now_ms` + Tokio monotonic timers).
pub trait Clock: Send + Sync {
    /// Current wall-clock timestamp in epoch milliseconds.
    fn now_ms(&self) -> i64;

    /// Monotonic timestamp in milliseconds for relative deadline/elapsed checks.
    fn monotonic_ms(&self) -> u64;

    /// Asynchronously sleep for `duration`.
    fn sleep(&self, duration: Duration) -> SleepFuture<'_>;
}

/// Default production clock backed by `crate::types::now_ms` and `tokio::time`.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        crate::types::now_ms()
    }

    fn monotonic_ms(&self) -> u64 {
        static START: OnceLock<tokio::time::Instant> = OnceLock::new();
        let start = *START.get_or_init(tokio::time::Instant::now);
        tokio::time::Instant::now()
            .saturating_duration_since(start)
            .as_millis() as u64
    }

    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        Box::pin(tokio::time::sleep(duration))
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

    /// Deterministic, parallel-safe fake clock for unit tests.
    /// Never blocks on real wall-clock sleeps.
    pub(crate) struct FakeClock {
        now_ms: AtomicI64,
        monotonic_ms: AtomicU64,
        auto_advance: bool,
        sleeps: parking_lot::Mutex<Vec<Duration>>,
    }

    impl FakeClock {
        /// Creates a fake clock whose `sleep()` yields without advancing time.
        /// Use `advance()` to explicitly move time forward.
        pub(crate) fn instant_sleep(start_ms: i64) -> Self {
            Self {
                now_ms: AtomicI64::new(start_ms),
                monotonic_ms: AtomicU64::new(0),
                auto_advance: false,
                sleeps: parking_lot::Mutex::new(Vec::new()),
            }
        }

        /// Creates a fake clock whose `sleep(dur)` yields and advances both
        /// `now_ms` and `monotonic_ms` by `dur`.
        pub(crate) fn auto_advance(start_ms: i64) -> Self {
            Self {
                now_ms: AtomicI64::new(start_ms),
                monotonic_ms: AtomicU64::new(0),
                auto_advance: true,
                sleeps: parking_lot::Mutex::new(Vec::new()),
            }
        }

        #[allow(dead_code)]
        pub(crate) fn advance(&self, duration: Duration) {
            let ms = duration.as_millis() as u64;
            self.now_ms.fetch_add(ms as i64, Ordering::SeqCst);
            self.monotonic_ms.fetch_add(ms, Ordering::SeqCst);
        }

        pub(crate) fn recorded_sleeps(&self) -> Vec<Duration> {
            self.sleeps.lock().clone()
        }
    }

    impl Clock for FakeClock {
        fn now_ms(&self) -> i64 {
            self.now_ms.load(Ordering::SeqCst)
        }

        fn monotonic_ms(&self) -> u64 {
            self.monotonic_ms.load(Ordering::SeqCst)
        }

        fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
            Box::pin(async move {
                tokio::task::yield_now().await;
                self.sleeps.lock().push(duration);
                if self.auto_advance {
                    let ms = duration.as_millis() as u64;
                    self.now_ms.fetch_add(ms as i64, Ordering::SeqCst);
                    self.monotonic_ms.fetch_add(ms, Ordering::SeqCst);
                }
            })
        }
    }
}
