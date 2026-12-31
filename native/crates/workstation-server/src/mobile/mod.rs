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
pub use ports::{MobileClock, MobileCommandRunner, MobileEnv};
pub use runner::{run_mobile_verify, run_mobile_verify_with_policy, validate_mobile_spec};
pub(crate) use tools::run_tool;
pub use tools::{MobileToolBins, adb_bin, baguette_bin};
pub use workstation_domain::{MobileStep, MobileVerifySpec};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MobileStepResult {
    pub index: usize,
    pub action: String,
    pub label: String,
    pub status: String, // passed | failed | skipped
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot_path: Option<String>,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MobileRunResult {
    pub id: String,
    pub task_id: String,
    pub platform: String,
    pub device_id: String,
    pub status: String, // passed | failed | infra_busy
    pub passed: bool,
    pub summary: String,
    pub steps: Vec<MobileStepResult>,
    pub screenshots: Vec<String>,
    pub duration_ms: i64,
    pub created_at: i64,
}

pub fn to_value(r: &MobileRunResult) -> Value {
    serde_json::to_value(r).unwrap_or(Value::Null)
}
