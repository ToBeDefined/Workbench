//! 池槽位 reset 执行器：将 shell/verify 依赖从 Store 编排中解耦。

use std::path::Path;
use std::sync::Arc;
use workstation_application::BoxFuture;

/// 池目录释放时的 reset 命令执行端口。
///
/// `BoxFuture<bool>` 的成功值：true=reset 成功；false=失败（调用方应 quarantine）。
pub trait PoolResetRunner: Send + Sync {
    fn run<'a>(
        &'a self,
        cmd: &'a str,
        cwd: &'a Path,
        policy_profile: &'a str,
    ) -> BoxFuture<'a, bool>;
}

/// 测试与未接线场景的默认实现：不执行任何命令，视为成功。
pub struct NoopPoolResetRunner;

impl PoolResetRunner for NoopPoolResetRunner {
    fn run<'a>(
        &'a self,
        _cmd: &'a str,
        _cwd: &'a Path,
        _policy_profile: &'a str,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move { Ok(true) })
    }
}

/// 生产实现：走 verify 策略化 shell 捕获。
pub struct VerifyPoolResetRunner;

impl PoolResetRunner for VerifyPoolResetRunner {
    fn run<'a>(
        &'a self,
        cmd: &'a str,
        cwd: &'a Path,
        policy_profile: &'a str,
    ) -> BoxFuture<'a, bool> {
        let cmd = cmd.to_string();
        let cwd = cwd.to_path_buf();
        let policy_profile = policy_profile.to_string();
        Box::pin(async move {
            let r = crate::verify::run_shell_capture_with_policy(
                &cmd,
                &cwd,
                60_000,
                None,
                &policy_profile,
            )
            .await;
            Ok(r.exit_code == 0 && !r.timed_out)
        })
    }
}

pub type SharedPoolResetRunner = Arc<dyn PoolResetRunner>;

pub fn noop_pool_reset_runner() -> SharedPoolResetRunner {
    Arc::new(NoopPoolResetRunner)
}

pub fn verify_pool_reset_runner() -> SharedPoolResetRunner {
    Arc::new(VerifyPoolResetRunner)
}
