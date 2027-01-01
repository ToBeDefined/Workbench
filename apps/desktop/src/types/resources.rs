use super::{DeviceLease, PoolSlot};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Resources {
    #[serde(default)]
    pub pool_slots: Vec<PoolSlot>,
    #[serde(default)]
    pub devices: Vec<DeviceLease>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileStepResult {
    #[serde(default)]
    pub index: i64,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub screenshot_path: String,
    #[serde(default)]
    pub duration_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileRun {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub passed: bool,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub steps: Vec<MobileStepResult>,
    #[serde(default)]
    pub screenshots: Vec<String>,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileDevice {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub udid: String,
    #[serde(default)]
    pub serial: String,
    #[serde(default)]
    pub avd_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub runtime: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub lease_key: String,
    #[serde(default)]
    pub lease_state: String,
    #[serde(default)]
    pub holder_task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileDevicesResponse {
    #[serde(default)]
    pub devices: Vec<MobileDevice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileRunsResponse {
    #[serde(default)]
    pub runs: Vec<MobileRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DoctorCheck {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub checks: Vec<DoctorCheck>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SystemHealth {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub pid: u64,
    #[serde(default)]
    pub uptime_ms: i64,
    #[serde(default)]
    pub connected_clients: i64,
    #[serde(default)]
    pub socket_path: String,
}
