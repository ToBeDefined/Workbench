//! Headless iOS / Android build-install-launch-UI-verify-screenshot pipeline.
//! Uses baguette + simctl for iOS simulators and adb + uiautomator for Android.
//! Screenshots are written to artifacts/<taskId>/ as files; SQLite stores only paths and summaries.

mod build;
mod devices;
mod ports;
mod runner;
mod tools;
mod ui;

#[cfg(test)]
mod tests;

pub use devices::{
    boot_mobile_device, list_android_targets, list_ios_simulators, list_mobile_devices,
    shutdown_mobile_device,
};
pub use ports::{MobileContext, SystemCommandRunner, SystemMobileClock, SystemMobileEnv};
pub use runner::{run_mobile_verify, run_mobile_verify_with_policy};
pub use tools::{MobileToolBinsExt, adb_bin, baguette_bin, run_tool};
pub use workstation_application::mobile_policy::validate_mobile_spec;
pub use workstation_application::ports::{
    MobileClock, MobileCommandRunner, MobileDeviceLeaseStore, MobileEnv, MobileRunPersistence,
    MobileShellRunner, MobileStore, MobileToolBins,
};
pub use workstation_domain::{MobileStep, MobileVerifySpec};
pub use workstation_protocol::{MobileRunResult, MobileStepResult};

use serde_json::Value;

pub fn to_value(r: &MobileRunResult) -> Value {
    serde_json::to_value(r).unwrap_or(Value::Null)
}
