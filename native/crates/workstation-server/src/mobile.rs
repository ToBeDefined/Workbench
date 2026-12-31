//! Headless iOS / Android build-install-launch-UI-verify-screenshot pipeline.
//! Uses baguette + simctl for iOS simulators and adb + uiautomator for Android.
//! Screenshots are written to artifacts/<taskId>/ as files; SQLite stores only paths and summaries.

use crate::store::Store;
use crate::types::{DeviceLease, RpcError, RpcResult, new_id, now_ms, truncate_chars};
use crate::verify;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::process::Command;

pub use workstation_domain::{MobileStep, MobileVerifySpec};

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

fn find_on_path(name: &str) -> Option<String> {
    std::env::var("PATH").ok().and_then(|p| {
        p.split(':')
            .map(|d| Path::new(d).join(name))
            .find(|c| c.is_file())
            .map(|p| p.to_string_lossy().into_owned())
    })
}

#[derive(Debug, Clone, Default)]
pub struct MobileToolBins {
    pub baguette: Option<String>,
    pub xcrun: Option<String>,
    pub adb: Option<String>,
}

impl From<&crate::ServerConfig> for MobileToolBins {
    fn from(cfg: &crate::ServerConfig) -> Self {
        Self {
            baguette: cfg.baguette_bin.clone(),
            xcrun: cfg.xcrun_bin.clone(),
            adb: cfg.adb_bin.clone(),
        }
    }
}

impl MobileToolBins {
    pub fn baguette_bin(&self) -> String {
        if let Some(v) = self.baguette.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        baguette_bin()
    }

    pub fn xcrun_bin(&self) -> String {
        if let Some(v) = self.xcrun.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        xcrun_bin()
    }

    pub fn adb_bin(&self) -> String {
        if let Some(v) = self.adb.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        adb_bin()
    }
}

pub fn baguette_bin() -> String {
    if let Ok(v) = std::env::var("WORKSTATION_BAGUETTE_BIN")
        && !v.trim().is_empty()
    {
        return v;
    }
    for p in ["/opt/homebrew/bin/baguette", "/usr/local/bin/baguette"] {
        if Path::new(p).is_file() {
            return p.to_string();
        }
    }
    find_on_path("baguette").unwrap_or_else(|| "baguette".into())
}

fn xcrun_bin() -> String {
    if let Ok(v) = std::env::var("WORKSTATION_XCRUN_BIN")
        && !v.trim().is_empty()
    {
        return v;
    }
    if Path::new("/usr/bin/xcrun").is_file() {
        "/usr/bin/xcrun".into()
    } else {
        find_on_path("xcrun").unwrap_or_else(|| "xcrun".into())
    }
}

pub fn adb_bin() -> String {
    if let Ok(v) = std::env::var("WORKSTATION_ADB_BIN")
        && !v.trim().is_empty()
    {
        return v;
    }
    if let Ok(ah) = std::env::var("ANDROID_HOME") {
        let p = Path::new(&ah).join("platform-tools/adb");
        if p.is_file() {
            return p.to_string_lossy().into_owned();
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = Path::new(&home).join("Library/Android/sdk/platform-tools/adb");
        if p.is_file() {
            return p.to_string_lossy().into_owned();
        }
    }
    find_on_path("adb").unwrap_or_else(|| "adb".into())
}

fn emulator_bin() -> String {
    if let Ok(v) = std::env::var("WORKSTATION_EMULATOR_BIN")
        && !v.trim().is_empty()
    {
        return v;
    }
    if let Ok(ah) = std::env::var("ANDROID_HOME") {
        let p = Path::new(&ah).join("emulator/emulator");
        if p.is_file() {
            return p.to_string_lossy().into_owned();
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = Path::new(&home).join("Library/Android/sdk/emulator/emulator");
        if p.is_file() {
            return p.to_string_lossy().into_owned();
        }
    }
    find_on_path("emulator").unwrap_or_else(|| "emulator".into())
}

fn android_home() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("ANDROID_HOME")
        && Path::new(&v).is_dir()
    {
        return Some(PathBuf::from(v));
    }
    std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join("Library/Android/sdk"))
        .filter(|p| p.is_dir())
}

#[cfg(unix)]
struct ProcessGroupGuard {
    pgid: Option<i32>,
}

#[cfg(unix)]
impl ProcessGroupGuard {
    fn new(pgid: i32) -> Self {
        Self {
            pgid: (pgid > 0).then_some(pgid),
        }
    }

    fn kill_now(&mut self) {
        if let Some(pgid) = self.pgid.take() {
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }

    fn disarm(&mut self) {
        self.pgid = None;
    }
}

#[cfg(unix)]
impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

async fn run_tool_raw(
    program: &str,
    args: &[String],
    timeout_ms: u64,
    cwd: Option<&Path>,
) -> (i64, Vec<u8>, String, bool) {
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    cmd.kill_on_drop(true);
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return (
                -1,
                Vec::new(),
                format!("spawn {} failed: {}", program, e),
                false,
            );
        }
    };
    #[cfg(unix)]
    let mut pg_guard = ProcessGroupGuard::new(child.id().unwrap_or(0) as i32);
    let out_pipe = child.stdout.take().unwrap();
    let err_pipe = child.stderr.take().unwrap();
    let (otx, mut orx) = tokio::sync::oneshot::channel::<Vec<u8>>();
    let (etx, mut erx) = tokio::sync::oneshot::channel::<String>();
    let out_task = tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut r = out_pipe;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 32768];
        loop {
            match r.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if buf.len() < 32 * 1024 * 1024 {
                        buf.extend_from_slice(&chunk[..n.min(32 * 1024 * 1024 - buf.len())]);
                    }
                }
            }
        }
        let _ = otx.send(buf);
    });
    let err_task = tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut r = err_pipe;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 16384];
        loop {
            match r.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if buf.len() < 512 * 1024 {
                        buf.extend_from_slice(&chunk[..n.min(512 * 1024 - buf.len())]);
                    }
                }
            }
        }
        let _ = etx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    let st = tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait()).await;
    match st {
        Ok(Ok(s)) => {
            #[cfg(unix)]
            pg_guard.disarm();
            let out = tokio::time::timeout(Duration::from_secs(2), &mut orx)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            let err = tokio::time::timeout(Duration::from_secs(2), &mut erx)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            out_task.abort();
            err_task.abort();
            (s.code().unwrap_or(-1) as i64, out, err, false)
        }
        _ => {
            #[cfg(unix)]
            pg_guard.kill_now();
            let _ = child.kill().await;
            out_task.abort();
            err_task.abort();
            (
                -9,
                Vec::new(),
                format!("command timed out after {}ms", timeout_ms),
                true,
            )
        }
    }
}

pub(crate) async fn run_tool(
    program: &str,
    args: &[String],
    timeout_ms: u64,
) -> (i64, String, String, bool) {
    let (c, o, e, to) = run_tool_raw(program, args, timeout_ms, None).await;
    (c, String::from_utf8_lossy(&o).into_owned(), e, to)
}

fn svec(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}
fn i_str(v: f64) -> String {
    format!("{}", v.round() as i64)
}

pub async fn list_ios_simulators(tools: &MobileToolBins) -> Vec<Value> {
    let (code, out, _, _) = run_tool(
        &tools.xcrun_bin(),
        &svec(&["simctl", "list", "devices", "available", "-j"]),
        20_000,
    )
    .await;
    if code != 0 {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(&out) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    if let Some(map) = v.get("devices").and_then(Value::as_object) {
        let mut runtimes: Vec<String> = map.keys().cloned().collect();
        runtimes.sort();
        for rt in runtimes {
            let pretty_rt = rt
                .rsplit('.')
                .next()
                .unwrap_or(&rt)
                .replace('-', " ")
                .replace("iOS", "iOS ")
                .trim()
                .to_string();
            let pretty_rt = if pretty_rt.starts_with("iOS") {
                pretty_rt
            } else {
                format!("iOS {}", pretty_rt)
            };
            if let Some(arr) = map.get(&rt).and_then(Value::as_array) {
                for d in arr {
                    let name = d.get("name").and_then(Value::as_str).unwrap_or("iPhone");
                    let udid = d.get("udid").and_then(Value::as_str).unwrap_or("");
                    let state = d
                        .get("state")
                        .and_then(Value::as_str)
                        .unwrap_or("Shutdown")
                        .to_lowercase();
                    if udid.is_empty() {
                        continue;
                    }
                    items.push(json!({ "id": udid, "udid": udid, "name": name, "platform": "ios", "runtime": pretty_rt, "state": state }));
                }
            }
        }
    }
    items
}

pub async fn list_android_targets(tools: &MobileToolBins) -> Vec<Value> {
    let mut out_items: Vec<Value> = Vec::new();
    let adb = tools.adb_bin();
    let (code, out, _, _) = run_tool(&adb, &svec(&["devices", "-l"]), 10_000).await;
    let mut running_serials = std::collections::HashSet::new();
    if code == 0 {
        for line in out.lines().skip(1) {
            let line = line.trim();
            if line.is_empty() || line.starts_with('*') {
                continue;
            }
            let mut it = line.split_whitespace();
            if let Some(serial) = it.next() {
                let st = it.next().unwrap_or("");
                if st != "device" {
                    continue;
                }
                running_serials.insert(serial.to_string());
                out_items.push(json!({ "id": format!("android:{}", serial), "serial": serial, "name": serial, "platform": "android", "runtime": "ADB device", "state": "booted" }));
            }
        }
    }
    let (ec, eout, _, _) = run_tool(&emulator_bin(), &svec(&["-list-avds"]), 10_000).await;
    if ec == 0 {
        for l in eout.lines() {
            let avd = l.trim();
            if avd.is_empty() || avd.contains(' ') || avd.starts_with("INFO") {
                continue;
            }
            if running_serials
                .iter()
                .any(|s| s.contains(&avd.replace(' ', "_")))
            {
                continue;
            }
            out_items.push(json!({ "id": format!("avd:{}", avd), "avdName": avd, "name": avd, "platform": "android", "runtime": "AVD", "state": "shutdown" }));
        }
    }
    out_items
}

pub async fn list_mobile_devices(
    store: &Store,
    platform: Option<&str>,
    tools: &MobileToolBins,
) -> Value {
    let mut items = Vec::new();
    if platform.map(|p| p != "android").unwrap_or(true) {
        items.extend(list_ios_simulators(tools).await);
    }
    if platform.map(|p| p != "ios").unwrap_or(true) {
        items.extend(list_android_targets(tools).await);
    }
    let leases: Vec<DeviceLease> = store.list_devices().await;
    for it in items.iter_mut() {
        let key = lease_key_for(it);
        it["leaseKey"] = json!(key);
        let lease = leases.iter().find(|l| {
            l.device_id == key
                && l.lease_expires_at
                    .map(|exp| exp > now_ms())
                    .unwrap_or(false)
        });
        if let Some(l) = lease {
            it["leaseState"] = json!("leased");
            it["holderTaskId"] = json!(l.holder_task_id);
        } else {
            it["leaseState"] = json!("free");
        }
    }
    json!({ "devices": items, "tools": {
        "baguette": tools.baguette_bin(), "adb": tools.adb_bin(), "xcrun": tools.xcrun_bin(), "emulator": emulator_bin()
    }})
}

fn lease_key_for(item: &Value) -> String {
    let plat = item
        .get("platform")
        .and_then(Value::as_str)
        .unwrap_or("ios");
    if plat == "android" {
        if let Some(s) = item.get("serial").and_then(Value::as_str) {
            return format!("android:{}", s);
        }
        if let Some(a) = item.get("avdName").and_then(Value::as_str) {
            return format!("android-avd:{}", a);
        }
        return format!(
            "android:{}",
            item.get("id").and_then(Value::as_str).unwrap_or("")
        );
    }
    format!(
        "ios:{}",
        item.get("udid")
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("")
    )
}

struct DeviceSession {
    platform: String,
    device_key: String,
    udid_or_serial: String,
    screen_w: f64,
    screen_h: f64,
    booted_by_us: bool,
    child_pgid: i32,
    tools: MobileToolBins,
}

impl Drop for DeviceSession {
    fn drop(&mut self) {
        if self.child_pgid > 0 {
            #[cfg(unix)]
            unsafe {
                libc::kill(-self.child_pgid, libc::SIGKILL);
            }
        }
    }
}

async fn ios_screen_size(udid: &str, tools: &MobileToolBins) -> (f64, f64) {
    let bg = tools.baguette_bin();
    let (_, out, _, _) = run_tool(&bg, &svec(&["describe-ui", "--udid", udid]), 15_000).await;
    if let Ok(v) = serde_json::from_str::<Value>(&out)
        && let Some(sc) = v.get("screen")
    {
        let w = sc.get("width").and_then(Value::as_f64).unwrap_or(0.0);
        let h = sc.get("height").and_then(Value::as_f64).unwrap_or(0.0);
        if w > 10.0 && h > 10.0 {
            return (w, h);
        }
    }
    (402.0, 874.0)
}

async fn is_ios_booted(udid: &str, tools: &MobileToolBins) -> bool {
    let sims = list_ios_simulators(tools).await;
    sims.iter().any(|d| {
        d.get("udid").and_then(Value::as_str) == Some(udid)
            && d.get("state").and_then(Value::as_str) == Some("booted")
    })
}

async fn is_android_booted(serial: &str, tools: &MobileToolBins) -> bool {
    let adb = tools.adb_bin();
    let (c, out, _, _) = run_tool(
        &adb,
        &svec(&["-s", serial, "shell", "getprop", "sys.boot_completed"]),
        10_000,
    )
    .await;
    c == 0 && out.trim() == "1"
}

async fn free_emulator_port(tools: &MobileToolBins) -> u16 {
    for port in (5560..5660).step_by(2) {
        if !is_android_booted(&format!("emulator-{}", port), tools).await {
            // Also check serial exists in adb devices even if not fully booted
            let (c, out, _, _) = run_tool(&tools.adb_bin(), &svec(&["devices"]), 5_000).await;
            if c != 0 || !out.contains(&format!("emulator-{}", port)) {
                return port as u16;
            }
        }
    }
    5680
}

async fn acquire_session(
    store: &Store,
    task_id: &str,
    spec: &MobileVerifySpec,
    tools: &MobileToolBins,
) -> Result<DeviceSession, String> {
    let platform = if spec.platform.starts_with("android") {
        "android"
    } else {
        "ios"
    };
    let deadline = Instant::now() + Duration::from_millis(spec.lease_wait_ms.unwrap_or(20_000));
    loop {
        match platform {
            "ios" => {
                let sims = list_ios_simulators(tools).await;
                let candidate: Option<Value>;
                if let Some(want) = spec.device_id.as_deref().filter(|s| !s.trim().is_empty()) {
                    candidate = sims
                        .iter()
                        .find(|d| {
                            d.get("udid").and_then(Value::as_str) == Some(want)
                                || d.get("name").and_then(Value::as_str) == Some(want)
                        })
                        .cloned();
                    if candidate.is_none() {
                        return Err(format!("找不到指定的 iOS 模拟器: {}", want));
                    }
                } else {
                    let leases = store.list_devices().await;
                    let free = |d: &Value| {
                        let key = lease_key_for(d);
                        !leases.iter().any(|l| {
                            l.device_id == key
                                && l.holder_task_id.as_deref() != Some(task_id)
                                && l.lease_expires_at.map(|e| e > now_ms()).unwrap_or(false)
                        })
                    };
                    // Prefer shutdown sims so we never disturb user's active booted simulators
                    candidate = sims
                        .iter()
                        .find(|d| {
                            free(d) && d.get("state").and_then(Value::as_str) != Some("booted")
                        })
                        .cloned()
                        .or_else(|| sims.iter().find(|d| free(d)).cloned());
                    if candidate.is_none() {
                        return Err("所有 iOS 模拟器均被其他任务租约占用".into());
                    }
                }
                let cand = candidate.unwrap();
                let udid = cand
                    .get("udid")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let dkey = format!("ios:{}", udid);
                if store
                    .acquire_device(&dkey, task_id, 45 * 60_000)
                    .await
                    .is_ok()
                {
                    let _ = store
                        .upsert_devices(vec![DeviceLease {
                            device_id: dkey.clone(),
                            platform: "ios".into(),
                            name: cand
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("iPhone")
                                .into(),
                            state: "leased".into(),
                            holder_task_id: Some(task_id.into()),
                            lease_expires_at: Some(now_ms() + 45 * 60_000),
                        }])
                        .await;
                    let was_booted = is_ios_booted(&udid, tools).await;
                    if !was_booted {
                        let (bc, _, be, _) = run_tool(
                            &tools.baguette_bin(),
                            &svec(&["boot", "--udid", &udid]),
                            90_000,
                        )
                        .await;
                        if bc != 0 {
                            let (sc, _, se, _) = run_tool(
                                &tools.xcrun_bin(),
                                &svec(&["simctl", "boot", &udid]),
                                60_000,
                            )
                            .await;
                            if sc != 0 {
                                let _ = store.release_device(&dkey, task_id).await;
                                return Err(format!("模拟器无头启动失败: {} {}", be, se));
                            }
                        }
                        let _ = run_tool(
                            &tools.xcrun_bin(),
                            &svec(&["simctl", "bootstatus", &udid, "-b"]),
                            120_000,
                        )
                        .await;
                    }
                    let (w, h) = ios_screen_size(&udid, tools).await;
                    return Ok(DeviceSession {
                        platform: "ios".into(),
                        device_key: dkey,
                        udid_or_serial: udid,
                        screen_w: w,
                        screen_h: h,
                        booted_by_us: !was_booted,
                        child_pgid: 0,
                        tools: tools.clone(),
                    });
                }
            }
            _ => {
                let targets = list_android_targets(tools).await;
                let mut chosen_serial: Option<String> = None;
                let mut chosen_avd: Option<String> = None;
                let leases = store.list_devices().await;
                let free_key = |k: &str| {
                    !leases.iter().any(|l| {
                        l.device_id == k
                            && l.holder_task_id.as_deref() != Some(task_id)
                            && l.lease_expires_at.map(|e| e > now_ms()).unwrap_or(false)
                    })
                };

                if let Some(want) = spec
                    .device_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        spec.avd_name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    })
                {
                    if let Some(s) = want.strip_prefix("android:") {
                        chosen_serial = Some(s.to_string());
                    } else if let Some(a) = want.strip_prefix("avd:") {
                        chosen_avd = Some(a.to_string());
                    } else if targets
                        .iter()
                        .any(|t| t.get("serial").and_then(Value::as_str) == Some(want))
                    {
                        chosen_serial = Some(want.to_string());
                    } else {
                        chosen_avd = Some(want.to_string());
                    }
                } else {
                    // Prefer already running free emulator/device, else first AVD (headless boot)
                    for t in targets.iter().filter(|t| t.get("serial").is_some()) {
                        let k = lease_key_for(t);
                        if free_key(&k) {
                            chosen_serial = Some(
                                t.get("serial")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            );
                            break;
                        }
                    }
                    if chosen_serial.is_none() {
                        for t in targets.iter().filter(|t| t.get("avdName").is_some()) {
                            let k = lease_key_for(t);
                            if free_key(&k) {
                                chosen_avd = Some(
                                    t.get("avdName")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string(),
                                );
                                break;
                            }
                        }
                    }
                }

                if let Some(serial) = chosen_serial {
                    let dkey = format!("android:{}", serial);
                    if store
                        .acquire_device(&dkey, task_id, 45 * 60_000)
                        .await
                        .is_ok()
                    {
                        let _ = store
                            .upsert_devices(vec![DeviceLease {
                                device_id: dkey.clone(),
                                platform: "android".into(),
                                name: serial.clone(),
                                state: "leased".into(),
                                holder_task_id: Some(task_id.into()),
                                lease_expires_at: Some(now_ms() + 45 * 60_000),
                            }])
                            .await;
                        let was_booted = is_android_booted(&serial, tools).await;
                        if !was_booted {
                            let _ = run_tool(
                                &tools.adb_bin(),
                                &svec(&["-s", &serial, "wait-for-device"]),
                                60_000,
                            )
                            .await;
                            if !wait_android_boot(&serial, 90_000, tools).await {
                                let _ = store.release_device(&dkey, task_id).await;
                                return Err(format!(
                                    "Android 设备 {} 未能进入 boot_completed 状态",
                                    serial
                                ));
                            }
                        }
                        let (w, h) = android_screen_size(&serial, tools).await;
                        return Ok(DeviceSession {
                            platform: "android".into(),
                            device_key: dkey,
                            udid_or_serial: serial,
                            screen_w: w,
                            screen_h: h,
                            booted_by_us: !was_booted,
                            child_pgid: 0,
                            tools: tools.clone(),
                        });
                    }
                } else if let Some(avd) = chosen_avd {
                    let dkey = format!("android-avd:{}", avd);
                    if store
                        .acquire_device(&dkey, task_id, 45 * 60_000)
                        .await
                        .is_ok()
                    {
                        let _ = store
                            .upsert_devices(vec![DeviceLease {
                                device_id: dkey.clone(),
                                platform: "android".into(),
                                name: avd.clone(),
                                state: "leased".into(),
                                holder_task_id: Some(task_id.into()),
                                lease_expires_at: Some(now_ms() + 45 * 60_000),
                            }])
                            .await;
                        let port = free_emulator_port(tools).await;
                        let serial = format!("emulator-{}", port);
                        let emu = emulator_bin();
                        let mut cmd = Command::new(&emu);
                        cmd.args([
                            "-avd",
                            &avd,
                            "-port",
                            &port.to_string(),
                            "-no-window",
                            "-no-audio",
                            "-no-boot-anim",
                            "-no-snapshot-save",
                        ]);
                        cmd.stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null());
                        #[cfg(unix)]
                        cmd.process_group(0);
                        match cmd.spawn() {
                            Ok(mut child) => {
                                let pid = child.id().unwrap_or(0) as i32;
                                tokio::spawn(async move {
                                    let _ = child.wait().await;
                                });
                                if wait_android_boot(&serial, 150_000, tools).await {
                                    let (w, h) = android_screen_size(&serial, tools).await;
                                    return Ok(DeviceSession {
                                        platform: "android".into(),
                                        device_key: dkey,
                                        udid_or_serial: serial,
                                        screen_w: w,
                                        screen_h: h,
                                        booted_by_us: true,
                                        child_pgid: pid,
                                        tools: tools.clone(),
                                    });
                                } else {
                                    #[cfg(unix)]
                                    unsafe {
                                        libc::kill(-pid, libc::SIGKILL);
                                    }
                                    let _ = store.release_device(&dkey, task_id).await;
                                    return Err(format!("无头模拟器 AVD {} 启动超时 (150s)", avd));
                                }
                            }
                            Err(e) => {
                                let _ = store.release_device(&dkey, task_id).await;
                                return Err(format!(
                                    "无法启动 Android emulator 二进制 ({}): {}",
                                    emu, e
                                ));
                            }
                        }
                    }
                } else {
                    return Err("未找到可用 Android 设备或 AVD（或全部被租约占用）".into());
                }
            }
        }
        if Instant::now() >= deadline {
            return Err("设备租约等待超时（其他任务正在使用模拟器）".into());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn wait_android_boot(serial: &str, timeout_ms: u64, tools: &MobileToolBins) -> bool {
    let adb = tools.adb_bin();
    let _ = run_tool(
        &adb,
        &svec(&["-s", serial, "wait-for-device"]),
        timeout_ms.min(60_000),
    )
    .await;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        if is_android_booted(serial, tools).await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
    false
}

async fn android_screen_size(serial: &str, tools: &MobileToolBins) -> (f64, f64) {
    let (_, out, _, _) = run_tool(
        &tools.adb_bin(),
        &svec(&["-s", serial, "shell", "wm", "size"]),
        8_000,
    )
    .await;
    if let Some(pos) = out.find(':') {
        let nums: Vec<f64> = out[pos + 1..]
            .split_whitespace()
            .filter_map(|x| x.parse::<f64>().ok())
            .collect();
        if nums.len() >= 2 {
            return (nums[0], nums[1]);
        }
    }
    (1080.0, 2400.0)
}

async fn cleanup_session(
    store: &Store,
    task_id: &str,
    sess: &mut DeviceSession,
    shutdown_after: bool,
) {
    let _ = store.release_device(&sess.device_key, task_id).await;
    let _ = store
        .upsert_devices(vec![DeviceLease {
            device_id: sess.device_key.clone(),
            platform: sess.platform.clone(),
            name: sess.udid_or_serial.clone(),
            state: "idle".into(),
            holder_task_id: None,
            lease_expires_at: None,
        }])
        .await;
    if sess.booted_by_us && shutdown_after {
        if sess.platform == "ios" {
            let _ = run_tool(
                &sess.tools.xcrun_bin(),
                &svec(&["simctl", "shutdown", &sess.udid_or_serial]),
                30_000,
            )
            .await;
        } else {
            let _ = run_tool(
                &sess.tools.adb_bin(),
                &svec(&["-s", &sess.udid_or_serial, "emu", "kill"]),
                10_000,
            )
            .await;
        }
        if sess.child_pgid > 0 {
            #[cfg(unix)]
            unsafe {
                libc::kill(-sess.child_pgid, libc::SIGTERM);
            }
            sess.child_pgid = 0;
        }
    } else if sess.child_pgid > 0 {
        // Leave emulator process alive (caller requested shutdown_after=false)
        sess.child_pgid = 0;
    }
}

fn png_ok(path: &Path) -> bool {
    std::fs::read(path)
        .map(|b| b.len() >= 64 && b.starts_with(&[0x89, b'P', b'N', b'G']))
        .unwrap_or(false)
}

fn safe_name(s: &str) -> String {
    let clean: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    truncate_chars(&clean, 40)
}

async fn take_screenshot(sess: &DeviceSession, out_path: &Path) -> Result<String, String> {
    if let Some(p) = out_path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    if sess.platform == "ios" {
        let pstr = out_path.to_string_lossy().into_owned();
        let (c, _, e, _) = run_tool(
            &sess.tools.baguette_bin(),
            &svec(&[
                "screenshot",
                "--udid",
                &sess.udid_or_serial,
                "--output",
                &pstr,
                "--format",
                "png",
                "--scale",
                "2",
            ]),
            30_000,
        )
        .await;
        if c != 0 || !png_ok(out_path) {
            let (c2, _, e2, _) = run_tool(
                &sess.tools.xcrun_bin(),
                &svec(&[
                    "simctl",
                    "io",
                    &sess.udid_or_serial,
                    "screenshot",
                    "--type=png",
                    &pstr,
                ]),
                30_000,
            )
            .await;
            if c2 != 0 || !png_ok(out_path) {
                return Err(format!("iOS 截图失败: {} {}", e, e2));
            }
        }
    } else {
        let (c, bytes, e, _) = run_tool_raw(
            &sess.tools.adb_bin(),
            &svec(&["-s", &sess.udid_or_serial, "exec-out", "screencap", "-p"]),
            30_000,
            None,
        )
        .await;
        if c != 0 || !bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
            return Err(format!("Android screencap 失败: {}", e));
        }
        std::fs::write(out_path, &bytes).map_err(|err| err.to_string())?;
    }
    if png_ok(out_path) {
        Ok(out_path.to_string_lossy().into_owned())
    } else {
        Err("截图文件无效或为空".into())
    }
}

async fn ui_text_haystack(sess: &DeviceSession) -> String {
    if sess.platform == "ios" {
        let (_, out, _, _) = run_tool(
            &sess.tools.baguette_bin(),
            &svec(&["describe-ui", "--udid", &sess.udid_or_serial, "--short"]),
            20_000,
        )
        .await;
        if let Ok(v) = serde_json::from_str::<Value>(&out) {
            let mut parts: Vec<String> = Vec::new();
            if let Some(t) = v.get("text").and_then(Value::as_array) {
                for x in t.iter().filter_map(Value::as_str) {
                    parts.push(x.to_string());
                }
            }
            if let Some(names) = v
                .get("affordances")
                .and_then(|a| a.get("tap"))
                .and_then(|t| t.get("names"))
                .and_then(Value::as_array)
            {
                for x in names.iter().filter_map(Value::as_str) {
                    parts.push(x.to_string());
                }
            }
            return parts.join("\n");
        }
        return out;
    }
    android_ui_nodes(&sess.udid_or_serial, &sess.tools)
        .await
        .iter()
        .map(|n| format!("{} {}", n.0, n.1))
        .collect::<Vec<_>>()
        .join("\n")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

// Returns (text, content_desc, cx, cy)
fn android_parse_nodes(xml: &str) -> Vec<(String, String, i64, i64)> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<node ") {
        let tail = &rest[start..];
        let Some(end) = tail.find('>') else {
            break;
        };
        let tag = &tail[..end];
        let attr = |name: &str| -> String {
            let pat = format!("{}=\"", name);
            tag.find(&pat)
                .and_then(|i| {
                    let sub = &tag[i + pat.len()..];
                    sub.find('"').map(|j| xml_unescape(&sub[..j]))
                })
                .unwrap_or_default()
        };
        let text = attr("text");
        let desc = attr("content-desc");
        let bounds = attr("bounds");
        if !text.is_empty() || !desc.is_empty() {
            let nums: Vec<i64> = bounds
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|s| s.parse::<i64>().ok())
                .collect();
            if nums.len() >= 4 {
                out.push((text, desc, (nums[0] + nums[2]) / 2, (nums[1] + nums[3]) / 2));
            } else {
                out.push((text, desc, -1, -1));
            }
        }
        rest = &tail[end + 1..];
    }
    out
}

async fn android_ui_nodes(serial: &str, tools: &MobileToolBins) -> Vec<(String, String, i64, i64)> {
    let adb = tools.adb_bin();
    let (c, _out, _, _) = run_tool(
        &adb,
        &svec(&[
            "-s",
            serial,
            "shell",
            "uiautomator",
            "dump",
            "/sdcard/workstation_ui.xml",
        ]),
        20_000,
    )
    .await;
    if c != 0 {
        return Vec::new();
    }
    let (_, xml, _, _) = run_tool(
        &adb,
        &svec(&["-s", serial, "shell", "cat", "/sdcard/workstation_ui.xml"]),
        15_000,
    )
    .await;
    android_parse_nodes(&xml)
}

async fn step_result_error_screenshot(
    sess: &DeviceSession,
    dir: &Path,
    idx: usize,
) -> Option<String> {
    let p = dir.join(format!("failure-step-{}.png", idx));
    take_screenshot(sess, &p).await.ok()
}

pub async fn run_mobile_verify(
    store: &Store,
    task_id: &str,
    cwd: &Path,
    spec: &MobileVerifySpec,
    tools: &MobileToolBins,
) -> MobileRunResult {
    run_mobile_verify_with_policy(store, task_id, cwd, spec, tools, "A2").await
}

pub async fn run_mobile_verify_with_policy(
    store: &Store,
    task_id: &str,
    cwd: &Path,
    spec: &MobileVerifySpec,
    tools: &MobileToolBins,
    autonomy_profile: &str,
) -> MobileRunResult {
    let started = Instant::now();
    let run_id = new_id("mob");
    let platform = if spec.platform.to_lowercase().starts_with("android") {
        "android".to_string()
    } else {
        "ios".to_string()
    };
    let mut spec = spec.clone();
    spec.platform = platform.clone();

    let art_dir = store.artifacts_dir().join(task_id);
    let _ = std::fs::create_dir_all(&art_dir);

    let mut sess = match acquire_session(store, task_id, &spec, tools).await {
        Ok(s) => s,
        Err(e) => {
            let msg = if e.contains("租约") || e.contains("占用") {
                "移动设备全部占用（infra_busy，未消耗模型预算）"
            } else {
                "移动设备准备失败"
            };
            let res = MobileRunResult {
                id: run_id,
                task_id: task_id.into(),
                platform: platform.clone(),
                device_id: spec.device_id.clone().unwrap_or_default(),
                status: if msg.contains("infra_busy") {
                    "infra_busy".into()
                } else {
                    "failed".into()
                },
                passed: false,
                summary: format!("{}: {}", msg, e),
                steps: Vec::new(),
                screenshots: Vec::new(),
                duration_ms: started.elapsed().as_millis() as i64,
                created_at: now_ms(),
            };
            persist_run(store, &res).await;
            return res;
        }
    };

    let mut steps_out: Vec<MobileStepResult> = Vec::new();
    let mut screenshots: Vec<String> = Vec::new();
    let mut failure: Option<String> = None;
    let mut bundle_id = spec.bundle_id.clone().unwrap_or_default();
    let mut pkg_name = spec.package_name.clone().unwrap_or_default();
    let mut activity = spec.activity.clone();

    // Build
    if !spec.skip_build.unwrap_or(false) {
        let build_start = Instant::now();
        if let Some(bc) = spec
            .build_command
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            let r =
                verify::run_shell_capture_with_policy(bc, cwd, 15 * 60_000, None, autonomy_profile)
                    .await;
            let passed = r.exit_code == 0 && !r.timed_out;
            steps_out.push(MobileStepResult {
                index: steps_out.len(),
                action: "build".into(),
                label: bc.into(),
                status: if passed { "passed" } else { "failed" }.into(),
                detail: if passed {
                    format!("构建成功 ({}ms)", r.duration_ms)
                } else {
                    format!(
                        "构建失败 (exit={}):\n{}",
                        r.exit_code,
                        truncate_chars(&(r.stderr.clone() + "\n" + &r.stdout), 2000)
                    )
                },
                screenshot_path: None,
                duration_ms: build_start.elapsed().as_millis() as i64,
            });
            if !passed {
                failure = Some(
                    if r.exit_code == 126 && r.stderr.contains("blocked by shell policy") {
                        format!("应用构建命令被安全策略拒绝: {}", r.stderr)
                    } else {
                        "应用构建失败（build_command 非零退出）".into()
                    },
                );
            }
        } else if platform == "ios" && spec.app_path.as_deref().unwrap_or("").is_empty() {
            match build_ios_app(cwd, &sess.udid_or_serial, &spec, &art_dir, &sess.tools).await {
                Ok((app_path, bid)) => {
                    spec.app_path = Some(app_path);
                    if bundle_id.is_empty() {
                        bundle_id = bid;
                    }
                    steps_out.push(MobileStepResult {
                        index: steps_out.len(),
                        action: "build".into(),
                        label: "xcodebuild build".into(),
                        status: "passed".into(),
                        detail: format!(
                            "xcodebuild 构建成功，产物 {}",
                            spec.app_path.as_deref().unwrap_or("")
                        ),
                        screenshot_path: None,
                        duration_ms: build_start.elapsed().as_millis() as i64,
                    });
                }
                Err(e) => {
                    steps_out.push(MobileStepResult {
                        index: steps_out.len(),
                        action: "build".into(),
                        label: "xcodebuild".into(),
                        status: "failed".into(),
                        detail: e.clone(),
                        screenshot_path: None,
                        duration_ms: build_start.elapsed().as_millis() as i64,
                    });
                    failure = Some(format!("iOS xcodebuild 失败: {}", e));
                }
            }
        } else if platform == "android" && spec.apk_path.as_deref().unwrap_or("").is_empty() {
            match build_android_apk(cwd).await {
                Ok((apk, pkg, act)) => {
                    spec.apk_path = Some(apk);
                    if pkg_name.is_empty() {
                        pkg_name = pkg;
                    }
                    if activity.is_none() {
                        activity = act;
                    }
                    steps_out.push(MobileStepResult {
                        index: steps_out.len(),
                        action: "build".into(),
                        label: "gradlew assembleDebug".into(),
                        status: "passed".into(),
                        detail: format!(
                            "Gradle 构建成功: {}",
                            spec.apk_path.as_deref().unwrap_or("")
                        ),
                        screenshot_path: None,
                        duration_ms: build_start.elapsed().as_millis() as i64,
                    });
                }
                Err(e) => {
                    steps_out.push(MobileStepResult {
                        index: steps_out.len(),
                        action: "build".into(),
                        label: "gradle".into(),
                        status: "failed".into(),
                        detail: e.clone(),
                        screenshot_path: None,
                        duration_ms: build_start.elapsed().as_millis() as i64,
                    });
                    failure = Some(format!("Android 构建失败: {}", e));
                }
            }
        }
    }

    // Install
    if failure.is_none() && !spec.skip_install.unwrap_or(false) {
        let t0 = Instant::now();
        if platform == "ios" {
            if let Some(ap) = spec.app_path.as_deref().filter(|p| !p.is_empty()) {
                if bundle_id.is_empty() {
                    bundle_id = read_ios_bundle_id(Path::new(ap)).unwrap_or_default();
                }
                let (c, _, e, _) = run_tool(
                    &sess.tools.xcrun_bin(),
                    &svec(&["simctl", "install", &sess.udid_or_serial, ap]),
                    120_000,
                )
                .await;
                let ok = c == 0;
                if !ok {
                    failure = Some(format!("simctl install 失败: {}", e));
                }
                steps_out.push(MobileStepResult {
                    index: steps_out.len(),
                    action: "install".into(),
                    label: ap.into(),
                    status: if ok { "passed" } else { "failed" }.into(),
                    detail: if ok {
                        "simctl install 成功".into()
                    } else {
                        e.clone()
                    },
                    screenshot_path: None,
                    duration_ms: t0.elapsed().as_millis() as i64,
                });
            }
        } else if let Some(ap) = spec.apk_path.as_deref().filter(|p| !p.is_empty()) {
            let (c, o, e, _) = run_tool(
                &sess.tools.adb_bin(),
                &svec(&["-s", &sess.udid_or_serial, "install", "-r", ap]),
                120_000,
            )
            .await;
            let ok = c == 0 && !o.contains("Failure");
            if !ok {
                failure = Some(format!("adb install 失败: {}{}", o, e));
            }
            steps_out.push(MobileStepResult {
                index: steps_out.len(),
                action: "install".into(),
                label: ap.into(),
                status: if ok { "passed" } else { "failed" }.into(),
                detail: if ok {
                    "adb install 成功".into()
                } else {
                    (format!("{}{}", o, e)).chars().take(600).collect()
                },
                screenshot_path: None,
                duration_ms: t0.elapsed().as_millis() as i64,
            });
        }
    }

    // Launch
    if failure.is_none() && !spec.skip_launch.unwrap_or(false) {
        let t0 = Instant::now();
        if platform == "ios" && !bundle_id.is_empty() {
            let (c, _, e, _) = run_tool(
                &sess.tools.baguette_bin(),
                &svec(&[
                    "launch",
                    "--udid",
                    &sess.udid_or_serial,
                    "--bundle-id",
                    &bundle_id,
                    "--relaunch",
                ]),
                30_000,
            )
            .await;
            let mut ok = c == 0;
            if !ok {
                let (c2, _, _, _) = run_tool(
                    &sess.tools.xcrun_bin(),
                    &svec(&["simctl", "launch", &sess.udid_or_serial, &bundle_id]),
                    30_000,
                )
                .await;
                ok = c2 == 0;
            }
            if !ok {
                failure = Some(format!("启动 iOS 应用失败 (bundleId={}): {}", bundle_id, e));
            }
            steps_out.push(MobileStepResult {
                index: steps_out.len(),
                action: "launch".into(),
                label: bundle_id.clone(),
                status: if ok { "passed" } else { "failed" }.into(),
                detail: if ok { "应用已启动".into() } else { e },
                screenshot_path: None,
                duration_ms: t0.elapsed().as_millis() as i64,
            });
        } else if platform == "android" && !pkg_name.is_empty() {
            let mut ok = false;
            let mut err = String::new();
            if let Some(act) = activity.as_deref().filter(|a| !a.is_empty()) {
                let comp = if act.starts_with('.') {
                    format!("{}{}", pkg_name, act)
                } else {
                    act.to_string()
                };
                let (c, o, e, _) = run_tool(
                    &sess.tools.adb_bin(),
                    &svec(&[
                        "-s",
                        &sess.udid_or_serial,
                        "shell",
                        "am",
                        "start",
                        "-n",
                        &format!("{}/{}", pkg_name, comp),
                    ]),
                    20_000,
                )
                .await;
                ok = c == 0 && !o.contains("Error");
                err = format!("{}{}", o, e);
            }
            if !ok {
                let (c, o, e, _) = run_tool(
                    &sess.tools.adb_bin(),
                    &svec(&[
                        "-s",
                        &sess.udid_or_serial,
                        "shell",
                        "monkey",
                        "-p",
                        &pkg_name,
                        "-c",
                        "android.intent.category.LAUNCHER",
                        "1",
                    ]),
                    20_000,
                )
                .await;
                ok = c == 0 && !o.contains("No activities");
                if !ok {
                    err = format!("{}{}", o, e);
                }
            }
            if !ok {
                failure = Some(format!(
                    "启动 Android 应用失败 (package={}): {}",
                    pkg_name, err
                ));
            }
            steps_out.push(MobileStepResult {
                index: steps_out.len(),
                action: "launch".into(),
                label: pkg_name.clone(),
                status: if ok { "passed" } else { "failed" }.into(),
                detail: if ok {
                    "应用已启动".into()
                } else {
                    err.chars().take(500).collect()
                },
                screenshot_path: None,
                duration_ms: t0.elapsed().as_millis() as i64,
            });
        }
        if failure.is_none() {
            tokio::time::sleep(Duration::from_millis(900)).await;
        }
    }

    // User steps
    if failure.is_none() {
        for (i, st) in spec.steps.iter().enumerate() {
            let t0 = Instant::now();
            let label = st
                .label
                .clone()
                .or_else(|| st.text.clone())
                .unwrap_or_else(|| format!("步骤 {}", i + 1));
            let (ok, detail, shot) =
                exec_step(store, &art_dir, i, &mut sess, st, &mut screenshots).await;
            let status = if ok {
                "passed"
            } else if st.optional.unwrap_or(false) {
                "skipped"
            } else {
                "failed"
            };
            if !ok && !st.optional.unwrap_or(false) {
                failure = Some(format!("步骤 {}（{}）失败: {}", i + 1, st.action, detail));
            }
            steps_out.push(MobileStepResult {
                index: i,
                action: st.action.clone(),
                label,
                status: status.into(),
                detail,
                screenshot_path: shot,
                duration_ms: t0.elapsed().as_millis() as i64,
            });
            if failure.is_some() {
                break;
            }
        }
    }

    // Automatic failure screenshot so evidence is never missing
    if failure.is_some()
        && let Some(p) = step_result_error_screenshot(&sess, &art_dir, steps_out.len()).await
        && !screenshots.contains(&p)
    {
        screenshots.push(p);
    }

    let passed = failure.is_none();
    let summary = if passed {
        let shots = screenshots.len();
        format!(
            "移动端验证通过：{} 平台设备 {}，共 {} 个步骤全部成功，{} 张截图证据。",
            platform,
            sess.udid_or_serial,
            steps_out.iter().filter(|s| s.status == "passed").count(),
            shots
        )
    } else {
        let mut msg = format!(
            "移动端验证未通过：{}",
            failure.unwrap_or_else(|| "未知原因".into())
        );
        msg.push_str(&format!(
            "\n证据截图 {} 张（路径随详情提供）。\n当前屏幕可读文本摘要：\n{}",
            screenshots.len(),
            truncate_chars(&ui_text_haystack(&sess).await, 700)
        ));
        msg
    };

    cleanup_session(
        store,
        task_id,
        &mut sess,
        spec.shutdown_after.unwrap_or(true),
    )
    .await;

    let res = MobileRunResult {
        id: run_id,
        task_id: task_id.into(),
        platform: platform.clone(),
        device_id: sess.udid_or_serial.clone(),
        status: if passed {
            "passed".into()
        } else {
            "failed".into()
        },
        passed,
        summary,
        steps: steps_out,
        screenshots: screenshots.clone(),
        duration_ms: started.elapsed().as_millis() as i64,
        created_at: now_ms(),
    };
    persist_run(store, &res).await;
    store.append_event(Some(task_id.to_string()), None, "mobile_verify_completed", json!({
        "runId": res.id, "platform": res.platform, "deviceId": res.device_id, "passed": res.passed, "status": res.status,
        "summary": res.summary, "screenshots": res.screenshots, "stepCount": res.steps.len()
    })).await.ok();
    res
}

async fn persist_run(store: &Store, r: &MobileRunResult) {
    let v = to_value(r);
    store
        .insert_mobile_run(
            &r.id,
            &r.task_id,
            &r.platform,
            &r.device_id,
            &r.status,
            &r.summary,
            &v,
        )
        .await
        .ok();
}

async fn exec_step(
    _store: &Store,
    art_dir: &Path,
    idx: usize,
    sess: &mut DeviceSession,
    st: &MobileStep,
    screenshots: &mut Vec<String>,
) -> (bool, String, Option<String>) {
    let action = st.action.as_str();
    let text = st.text.as_deref().unwrap_or("").to_string();
    let timeout_ms = st.timeout_ms.unwrap_or(8_000).clamp(500, 120_000);

    match action {
        "wait" => {
            if text.is_empty() {
                tokio::time::sleep(Duration::from_millis(st.ms.unwrap_or(800).min(60_000))).await;
                return (true, format!("等待 {}ms", st.ms.unwrap_or(800)), None);
            }
            poll_text(sess, &text, true, timeout_ms).await
        }
        "assert_text" => poll_text(sess, &text, true, timeout_ms).await,
        "assert_not_text" => poll_text(sess, &text, false, timeout_ms).await,
        "screenshot" => {
            let fname = format!(
                "step{:02}-{}.png",
                idx + 1,
                safe_name(&text_label(st, "screen"))
            );
            let p = art_dir.join(&fname);
            match take_screenshot(sess, &p).await {
                Ok(path) => {
                    screenshots.push(path.clone());
                    (true, format!("截图已保存: {}", path), Some(path))
                }
                Err(e) => (false, e, None),
            }
        }
        "tap_text" | "tap_label" => {
            let target = if text.is_empty() {
                st.label.clone().unwrap_or_default()
            } else {
                text.clone()
            };
            if target.is_empty() {
                return (false, "tap_text 缺少 text/label".into(), None);
            }
            if sess.platform == "ios" {
                let (c, _, e, _) = run_tool(
                    &sess.tools.baguette_bin(),
                    &svec(&["tap", "--udid", &sess.udid_or_serial, "--label", &target]),
                    20_000,
                )
                .await;
                tokio::time::sleep(Duration::from_millis(400)).await;
                if c == 0 {
                    (true, format!("已按标签点击 '{}'", target), None)
                } else {
                    // Fallback: coordinate tap from full tree matching label
                    match ios_find_label_point(&sess.udid_or_serial, &target, &sess.tools).await {
                        Some((x, y)) => ios_tap_point(sess, x, y).await,
                        None => (
                            false,
                            format!("找不到可点击元素 '{}'（{}）", target, e),
                            None,
                        ),
                    }
                }
            } else {
                let nodes = android_ui_nodes(&sess.udid_or_serial, &sess.tools).await;
                let found = nodes
                    .iter()
                    .find(|n| n.0.contains(&target) || n.1.contains(&target))
                    .map(|n| (n.2, n.3));
                match found {
                    Some((cx, cy)) if cx >= 0 && cy >= 0 => {
                        let _ = run_tool(
                            &sess.tools.adb_bin(),
                            &svec(&[
                                "-s",
                                &sess.udid_or_serial,
                                "shell",
                                "input",
                                "tap",
                                &cx.to_string(),
                                &cy.to_string(),
                            ]),
                            15_000,
                        )
                        .await;
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        (
                            true,
                            format!("已点击文本 '{}' 中心坐标 ({},{})", target, cx, cy),
                            None,
                        )
                    }
                    _ => (false, format!("未在屏幕控件中找到文本 '{}'", target), None),
                }
            }
        }
        "tap" => {
            let x = st.x.unwrap_or(0.0);
            let y = st.y.unwrap_or(0.0);
            if sess.platform == "ios" {
                ios_tap_point(sess, x, y).await
            } else {
                let (c, _, e, _) = run_tool(
                    &sess.tools.adb_bin(),
                    &svec(&[
                        "-s",
                        &sess.udid_or_serial,
                        "shell",
                        "input",
                        "tap",
                        &i_str(x),
                        &i_str(y),
                    ]),
                    15_000,
                )
                .await;
                tokio::time::sleep(Duration::from_millis(400)).await;
                (
                    c == 0,
                    if c == 0 {
                        format!("坐标点击 ({},{}) 成功", x, y)
                    } else {
                        e
                    },
                    None,
                )
            }
        }
        "type_text" => {
            if text.is_empty() {
                return (false, "type_text 文本为空".into(), None);
            }
            if sess.platform == "ios" {
                if text.is_ascii() {
                    let (c, _, e, _) = run_tool(
                        &sess.tools.baguette_bin(),
                        &svec(&["type", "--udid", &sess.udid_or_serial, "--text", &text]),
                        20_000,
                    )
                    .await;
                    (
                        c == 0,
                        if c == 0 {
                            format!("已输入文本 ({} 字符)", text.chars().count())
                        } else {
                            format!("输入失败: {}", e)
                        },
                        None,
                    )
                } else {
                    // Unicode via baguette paste (pasteboard + Cmd+V)
                    let (c, _, e, _) = run_tool(
                        &sess.tools.baguette_bin(),
                        &svec(&[
                            "paste",
                            "--udid",
                            &sess.udid_or_serial,
                            "--text",
                            &text,
                            "--press",
                        ]),
                        20_000,
                    )
                    .await;
                    (
                        c == 0,
                        if c == 0 {
                            format!(
                                "已通过剪贴板输入 Unicode 文本 ({} 字符)",
                                text.chars().count()
                            )
                        } else {
                            format!("Unicode 粘贴输入失败: {}", e)
                        },
                        None,
                    )
                }
            } else {
                let escaped = text
                    .replace('%', "%25")
                    .replace(' ', "%s")
                    .replace('&', "\\&")
                    .replace('\'', "\\'")
                    .replace('"', "\\\"");
                let (c, _, e, _) = run_tool(
                    &sess.tools.adb_bin(),
                    &svec(&[
                        "-s",
                        &sess.udid_or_serial,
                        "shell",
                        "input",
                        "text",
                        &escaped,
                    ]),
                    20_000,
                )
                .await;
                (
                    c == 0,
                    if c == 0 {
                        format!("ADB 输入文本成功 ({} 字符)", text.chars().count())
                    } else {
                        e
                    },
                    None,
                )
            }
        }
        "fill" => {
            let label = st.label.clone().unwrap_or_default();
            if sess.platform == "ios" {
                let (c, _, e, _) = run_tool(
                    &sess.tools.baguette_bin(),
                    &svec(&[
                        "fill",
                        "--udid",
                        &sess.udid_or_serial,
                        "--label",
                        &label,
                        "--text",
                        &text,
                    ]),
                    25_000,
                )
                .await;
                (
                    c == 0,
                    if c == 0 {
                        format!("输入框 '{}' 已填充", label)
                    } else {
                        e
                    },
                    None,
                )
            } else {
                let nodes = android_ui_nodes(&sess.udid_or_serial, &sess.tools).await;
                if let Some((cx, cy)) = nodes
                    .iter()
                    .find(|n| n.0.contains(&label) || n.1.contains(&label))
                    .map(|n| (n.2, n.3))
                    && cx >= 0
                {
                    let _ = run_tool(
                        &sess.tools.adb_bin(),
                        &svec(&[
                            "-s",
                            &sess.udid_or_serial,
                            "shell",
                            "input",
                            "tap",
                            &cx.to_string(),
                            &cy.to_string(),
                        ]),
                        10_000,
                    )
                    .await;
                }
                let escaped = text.replace(' ', "%s");
                let (c, _, e, _) = run_tool(
                    &sess.tools.adb_bin(),
                    &svec(&[
                        "-s",
                        &sess.udid_or_serial,
                        "shell",
                        "input",
                        "text",
                        &escaped,
                    ]),
                    15_000,
                )
                .await;
                (
                    c == 0,
                    if c == 0 {
                        "已填充文本".to_string()
                    } else {
                        e
                    },
                    None,
                )
            }
        }
        "swipe" => {
            let x1 = st.x.unwrap_or(sess.screen_w * 0.5);
            let y1 = st.y.unwrap_or(sess.screen_h * 0.7);
            let x2 = st.end_x.unwrap_or(sess.screen_w * 0.5);
            let y2 = st.end_y.unwrap_or(sess.screen_h * 0.3);
            if sess.platform == "ios" {
                let (c, _, e, _) = run_tool(
                    &sess.tools.baguette_bin(),
                    &svec(&[
                        "swipe",
                        "--udid",
                        &sess.udid_or_serial,
                        "--start-x",
                        &i_str(x1),
                        "--start-y",
                        &i_str(y1),
                        "--end-x",
                        &i_str(x2),
                        "--end-y",
                        &i_str(y2),
                        "--width",
                        &i_str(sess.screen_w),
                        "--height",
                        &i_str(sess.screen_h),
                    ]),
                    20_000,
                )
                .await;
                (c == 0, if c == 0 { "滑动成功".into() } else { e }, None)
            } else {
                let (c, _, e, _) = run_tool(
                    &sess.tools.adb_bin(),
                    &svec(&[
                        "-s",
                        &sess.udid_or_serial,
                        "shell",
                        "input",
                        "swipe",
                        &i_str(x1),
                        &i_str(y1),
                        &i_str(x2),
                        &i_str(y2),
                        "300",
                    ]),
                    15_000,
                )
                .await;
                (c == 0, if c == 0 { "ADB 滑动成功".into() } else { e }, None)
            }
        }
        "key" | "press_button" => {
            let k = if text.is_empty() {
                st.label.clone().unwrap_or_else(|| "back".into())
            } else {
                text.clone()
            };
            if sess.platform == "ios" {
                if action == "press_button"
                    || k == "home"
                    || k == "power"
                    || k == "volume-up"
                    || k == "volume-down"
                {
                    let btn = if k == "back" { "home" } else { k.as_str() };
                    let (c, _, e, _) = run_tool(
                        &sess.tools.baguette_bin(),
                        &svec(&["press", "--udid", &sess.udid_or_serial, "--button", btn]),
                        15_000,
                    )
                    .await;
                    (
                        c == 0,
                        if c == 0 {
                            format!("按键 {} 成功", btn)
                        } else {
                            e
                        },
                        None,
                    )
                } else {
                    let code = match k.to_lowercase().as_str() {
                        "enter" | "return" => "Enter",
                        "backspace" | "delete" => "Backspace",
                        "escape" | "esc" => "Escape",
                        _ => k.as_str(),
                    };
                    let (c, _, e, _) = run_tool(
                        &sess.tools.baguette_bin(),
                        &svec(&["key", "--udid", &sess.udid_or_serial, "--code", code]),
                        15_000,
                    )
                    .await;
                    (
                        c == 0,
                        if c == 0 {
                            format!("键盘按键 {} 成功", code)
                        } else {
                            e
                        },
                        None,
                    )
                }
            } else {
                let k_lower = k.to_lowercase();
                let code = match k_lower.as_str() {
                    "back" | "escape" | "esc" => "4",
                    "home" => "3",
                    "enter" | "return" => "66",
                    "backspace" | "delete" => "67",
                    "power" => "26",
                    "menu" => "82",
                    other => other,
                };
                let (c, _, e, _) = run_tool(
                    &sess.tools.adb_bin(),
                    &svec(&[
                        "-s",
                        &sess.udid_or_serial,
                        "shell",
                        "input",
                        "keyevent",
                        code,
                    ]),
                    15_000,
                )
                .await;
                (
                    c == 0,
                    if c == 0 {
                        format!("Android 按键 {} 成功", code)
                    } else {
                        e
                    },
                    None,
                )
            }
        }
        _ => (
            false,
            format!("不支持的移动端步骤 action '{}'", action),
            None,
        ),
    }
}

fn text_label(st: &MobileStep, def: &str) -> String {
    st.label
        .clone()
        .or_else(|| st.text.clone())
        .unwrap_or_else(|| def.to_string())
}

async fn poll_text(
    sess: &DeviceSession,
    needle: &str,
    expect_present: bool,
    timeout_ms: u64,
) -> (bool, String, Option<String>) {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let hay = ui_text_haystack(sess).await;
        let contains = hay.contains(needle);
        let last_excerpt = truncate_chars(&hay, 900);
        if (expect_present && contains) || (!expect_present && !contains) {
            return (
                true,
                if expect_present {
                    format!("屏幕包含预期文本 '{}'", needle)
                } else {
                    format!("屏幕已不包含文本 '{}'", needle)
                },
                None,
            );
        }
        if Instant::now() >= deadline {
            let why = if expect_present {
                format!(
                    "超时未找到预期文本 '{}'，当前屏幕文本: {}",
                    needle, last_excerpt
                )
            } else {
                format!(
                    "预期消失的文本仍存在 '{}'，当前屏幕文本: {}",
                    needle, last_excerpt
                )
            };
            return (false, why, None);
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}

async fn ios_tap_point(sess: &DeviceSession, x: f64, y: f64) -> (bool, String, Option<String>) {
    let (w, h) = if sess.screen_w > 10.0 {
        (sess.screen_w, sess.screen_h)
    } else {
        ios_screen_size(&sess.udid_or_serial, &sess.tools).await
    };
    let (c, _, e, _) = run_tool(
        &sess.tools.baguette_bin(),
        &svec(&[
            "tap",
            "--udid",
            &sess.udid_or_serial,
            "--x",
            &i_str(x),
            "--y",
            &i_str(y),
            "--width",
            &i_str(w),
            "--height",
            &i_str(h),
        ]),
        20_000,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    (
        c == 0,
        if c == 0 {
            format!("坐标点击 ({},{}) 成功", x, y)
        } else {
            format!("baguette 坐标点击失败: {}", e)
        },
        None,
    )
}

fn collect_label_points(v: &Value, target: &str, out: &mut Vec<(f64, f64)>) {
    if let Some(obj) = v.as_object() {
        let mut matched_label = false;
        for k in ["label", "title", "name", "identifier", "text", "value"] {
            if let Some(s) = obj.get(k).and_then(Value::as_str)
                && (s == target || s.contains(target))
            {
                matched_label = true;
                break;
            }
        }
        if matched_label
            && let Some(fr) = obj
                .get("frame")
                .or_else(|| obj.get("rect"))
                .or_else(|| obj.get("bounds"))
        {
            let x = fr.get("x").and_then(Value::as_f64).unwrap_or(-1.0);
            let y = fr.get("y").and_then(Value::as_f64).unwrap_or(-1.0);
            let w = fr.get("width").and_then(Value::as_f64).unwrap_or(0.0);
            let h = fr.get("height").and_then(Value::as_f64).unwrap_or(0.0);
            if x >= 0.0 && w > 0.0 {
                out.push((x + w / 2.0, y + h / 2.0));
            }
        }
        for (_, val) in obj {
            collect_label_points(val, target, out);
        }
    } else if let Some(arr) = v.as_array() {
        for item in arr {
            collect_label_points(item, target, out);
        }
    }
}

async fn ios_find_label_point(
    udid: &str,
    label: &str,
    tools: &MobileToolBins,
) -> Option<(f64, f64)> {
    let (_, out, _, _) = run_tool(
        &tools.baguette_bin(),
        &svec(&["describe-ui", "--udid", udid]),
        15_000,
    )
    .await;
    let v: Value = serde_json::from_str(&out).ok()?;
    let mut pts = Vec::new();
    collect_label_points(&v, label, &mut pts);
    pts.into_iter().next()
}

fn read_ios_bundle_id(app: &Path) -> Option<String> {
    let info = app.join("Info.plist");
    if !info.is_file() {
        return None;
    }
    let out = std::process::Command::new("/usr/bin/plutil")
        .args([
            "-extract",
            "CFBundleIdentifier",
            "raw",
            "-o",
            "-",
            info.to_str()?,
        ])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !s.is_empty() { Some(s) } else { None }
}

fn find_files_ext(dir: &Path, ext: &str, max_depth: usize, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > max_depth {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            if name == "Pods" || name == "node_modules" || name == "DerivedData" {
                continue;
            }
            find_files_ext(&p, ext, max_depth, depth + 1, out);
        } else if name.ends_with(ext) {
            out.push(p);
        }
    }
}

fn find_dirs_named_suffix(
    dir: &Path,
    suffix: &str,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<PathBuf>,
) {
    if depth > max_depth {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        if name.ends_with(suffix) {
            out.push(p.clone());
            continue;
        }
        find_dirs_named_suffix(&p, suffix, depth + 1, max_depth, out);
    }
}

async fn build_ios_app(
    cwd: &Path,
    udid: &str,
    spec: &MobileVerifySpec,
    art_dir: &Path,
    tools: &MobileToolBins,
) -> Result<(String, String), String> {
    let mut ws = Vec::new();
    find_dirs_named_suffix(cwd, ".xcworkspace", 0, 3, &mut ws);
    ws.retain(|p| !p.to_string_lossy().contains("Pods/Pods.xcworkspace"));
    let mut proj = Vec::new();
    find_dirs_named_suffix(cwd, ".xcodeproj", 0, 3, &mut proj);

    let container_flag = if let Some(w) = spec.workspace.as_deref().filter(|s| !s.is_empty()) {
        let p = if Path::new(w).is_absolute() {
            PathBuf::from(w)
        } else {
            cwd.join(w)
        };
        Some(("-workspace", p))
    } else if !ws.is_empty() {
        ws.sort();
        Some(("-workspace", ws[0].clone()))
    } else if let Some(pr) = spec.project.as_deref().filter(|s| !s.is_empty()) {
        let p = if Path::new(pr).is_absolute() {
            PathBuf::from(pr)
        } else {
            cwd.join(pr)
        };
        Some(("-project", p))
    } else if !proj.is_empty() {
        proj.sort();
        Some(("-project", proj[0].clone()))
    } else {
        None
    };
    let Some((cflag, cpath)) = container_flag else {
        return Err(format!(
            "在 {} 下未找到 .xcworkspace 或 .xcodeproj（可配置 build_command 或 appPath）",
            cwd.display()
        ));
    };

    let mut scheme = spec.scheme.clone().unwrap_or_default();
    if scheme.is_empty() {
        let cstr = cpath.to_string_lossy().into_owned();
        let args = vec![cflag.to_string(), cstr, "-list".into(), "-json".into()];
        let (c, out, _, _) = run_tool(&tools.xcrun_bin(), &args, 60_000).await;
        if c == 0
            && let Ok(v) = serde_json::from_str::<Value>(&out)
            && let Some(sc) = v
                .get("workspace")
                .and_then(|w| w.get("schemes"))
                .or_else(|| v.get("project").and_then(|p| p.get("schemes")))
                .and_then(Value::as_array)
        {
            let names: Vec<&str> = sc.iter().filter_map(Value::as_str).collect();
            // Prefer scheme matching project name if available
            let proj_stem = cpath
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            scheme = names
                .iter()
                .find(|n| **n == proj_stem)
                .map(|s| s.to_string())
                .unwrap_or_else(|| names.first().map(|s| s.to_string()).unwrap_or_default());
        }
        if scheme.is_empty() {
            scheme = cpath
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
        }
    }

    let dd = art_dir.join("derived-data");
    let dd_s = dd.to_string_lossy().into_owned();
    let cstr = cpath.to_string_lossy().into_owned();
    let args = vec![
        cflag.to_string(),
        cstr,
        "-scheme".into(),
        scheme,
        "-sdk".into(),
        "iphonesimulator".into(),
        "-destination".into(),
        format!("platform=iOS Simulator,id={}", udid),
        "-derivedDataPath".into(),
        dd_s.clone(),
        "CODE_SIGNING_ALLOWED=NO".into(),
        "build".into(),
    ];
    let (code, stdout, stderr, to) = run_tool(&tools.xcrun_bin(), &args, 15 * 60_000).await;
    let combined = format!("{}\n{}", stderr, stdout);
    let log_path = art_dir.join("xcodebuild.log");
    let _ = std::fs::write(&log_path, combined.as_bytes());
    if code != 0 || to {
        let d = workstation_log_digest::digest_text(
            &combined,
            workstation_log_digest::DigestLimits::default(),
        );
        return Err(format!(
            "xcodebuild exit={} timeout={}，日志: {}\n摘要: {}",
            code,
            to,
            log_path.display(),
            d.summary
        ));
    }

    let mut apps = Vec::new();
    find_dirs_named_suffix(&dd.join("Build/Products"), ".app", 0, 3, &mut apps);
    apps.retain(|p| {
        !p.file_name()
            .map(|n| n.to_string_lossy().contains("UITests-Runner"))
            .unwrap_or(false)
    });
    if apps.is_empty() {
        return Err(format!("构建成功但未在 {} 找到 .app 产物", dd.display()));
    }
    apps.sort();
    let ap = apps[0].clone();
    let bid = read_ios_bundle_id(&ap).unwrap_or_default();
    Ok((ap.to_string_lossy().into_owned(), bid))
}

fn find_apk_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 7 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name == "androidTest" {
            continue;
        }
        if name == "outputs" {
            let apkdir = p.join("apk");
            let mut direct = Vec::new();
            find_files_ext(&apkdir, ".apk", 4, 0, &mut direct);
            out.extend(direct);
        } else {
            find_apk_files(&p, depth + 1, out);
        }
    }
}

async fn build_android_apk(cwd: &Path) -> Result<(String, String, Option<String>), String> {
    let gradlew = if cwd.join("gradlew").is_file() {
        cwd.join("gradlew")
    } else {
        PathBuf::from("gradle")
    };
    let t = verify::run_shell_capture_with_policy(
        &format!(
            "{} :app:assembleDebug",
            shell_quote(&gradlew.to_string_lossy())
        ),
        cwd,
        15 * 60_000,
        None,
        "A2",
    )
    .await;
    if t.exit_code != 0 || t.timed_out {
        let d = workstation_log_digest::digest_text(
            &(t.stderr.clone() + "\n" + &t.stdout),
            workstation_log_digest::DigestLimits::default(),
        );
        return Err(format!(
            "gradlew assembleDebug 失败 (exit={}, timeout={}): {}",
            t.exit_code, t.timed_out, d.summary
        ));
    }
    let mut apks = Vec::new();
    find_apk_files(cwd, 0, &mut apks);
    if apks.is_empty() {
        return Err("Gradle 构建完成但未找到 .apk 文件".into());
    }
    apks.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    let apk = apks.last().unwrap().clone();

    let mut pkg = String::new();
    let mut act = None;
    if let Some(ah) = android_home() {
        let bt = ah.join("build-tools");
        let mut aapt2 = None;
        if let Ok(rd) = std::fs::read_dir(&bt) {
            let mut vers: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            vers.sort();
            for v in vers.iter().rev() {
                let c = v.join("aapt2");
                if c.is_file() {
                    aapt2 = Some(c);
                    break;
                }
            }
        }
        if let Some(bin) = aapt2 {
            let (c, out, _, _) = run_tool(
                &bin.to_string_lossy(),
                &svec(&["dump", "badging", &apk.to_string_lossy()]),
                20_000,
            )
            .await;
            if c == 0 {
                for l in out.lines() {
                    if l.starts_with("package: name='") {
                        if let Some(s) = l.split('\'').nth(1) {
                            pkg = s.to_string();
                        }
                    } else if l.starts_with("launchable-activity: name='")
                        && let Some(s) = l.split('\'').nth(1)
                    {
                        act = Some(s.to_string());
                    }
                }
            }
        }
    }
    Ok((apk.to_string_lossy().into_owned(), pkg, act))
}

fn shell_quote(s: &str) -> String {
    if s.contains(' ') {
        format!("'{}'", s.replace('\'', "'\\''"))
    } else {
        s.to_string()
    }
}

pub async fn shutdown_mobile_device(device_key: &str, tools: &MobileToolBins) -> RpcResult<bool> {
    if let Some(udid) = device_key.strip_prefix("ios:") {
        let (c, _, e, _) = run_tool(
            &tools.xcrun_bin(),
            &svec(&["simctl", "shutdown", udid]),
            30_000,
        )
        .await;
        if c != 0 {
            return Err(RpcError::new(
                "UPSTREAM_ERROR",
                format!("simctl shutdown failed: {}", e),
            ));
        }
        Ok(true)
    } else if let Some(avd) = device_key.strip_prefix("android-avd:") {
        let (c, _, e, _) = run_tool(&emulator_bin(), &svec(&["-list-avds"]), 10_000).await;
        let _ = (c, e, avd);
        Err(RpcError::invalid(
            "shut down Android emulator by its serial (android:emulator-XXXX)",
        ))
    } else if let Some(serial) = device_key.strip_prefix("android:") {
        let (c, _, _e, _) = run_tool(
            &tools.adb_bin(),
            &svec(&["-s", serial, "emu", "kill"]),
            15_000,
        )
        .await;
        if c != 0 {
            let _ = run_tool(
                &tools.adb_bin(),
                &svec(&["-s", serial, "reboot", "-p"]),
                15_000,
            )
            .await;
        }
        Ok(true)
    } else {
        Err(RpcError::invalid(
            "invalid deviceKey (expected ios:<udid> or android:<serial>)",
        ))
    }
}

pub async fn boot_mobile_device(device_key: &str, tools: &MobileToolBins) -> RpcResult<bool> {
    if let Some(udid) = device_key.strip_prefix("ios:") {
        let (c, _, e, _) = run_tool(
            &tools.baguette_bin(),
            &svec(&["boot", "--udid", udid]),
            90_000,
        )
        .await;
        if c != 0 {
            let _ = run_tool(&tools.xcrun_bin(), &svec(&["simctl", "boot", udid]), 60_000).await;
        }
        let (bc, _, be, _) = run_tool(
            &tools.xcrun_bin(),
            &svec(&["simctl", "bootstatus", udid, "-b"]),
            120_000,
        )
        .await;
        if bc != 0 {
            return Err(RpcError::new(
                "UPSTREAM_ERROR",
                format!("bootstatus failed: {} {}", e, be),
            ));
        }
        Ok(true)
    } else {
        Err(RpcError::invalid(
            "boot via task verification for Android AVDs (or start emulator)",
        ))
    }
}
