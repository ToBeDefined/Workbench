use super::MobileVerifySpec;
use super::tools::{MobileToolBins, run_tool, svec};
use crate::store::Store;
use crate::types::{DeviceLease, RpcError, RpcResult, now_ms};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::process::Command;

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
    let emu = tools.emulator_bin();
    let adb_args = svec(&["devices", "-l"]);
    let emu_args = svec(&["-list-avds"]);
    let ((code, out, _, _), (ec, eout, _, _)) = tokio::join!(
        run_tool(&adb, &adb_args, 10_000),
        run_tool(&emu, &emu_args, 10_000),
    );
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
    let want_ios = platform.map(|p| p != "android").unwrap_or(true);
    let want_android = platform.map(|p| p != "ios").unwrap_or(true);
    let (ios_items, android_items, leases): (Vec<Value>, Vec<Value>, Vec<DeviceLease>) = tokio::join!(
        async {
            if want_ios {
                list_ios_simulators(tools).await
            } else {
                Vec::new()
            }
        },
        async {
            if want_android {
                list_android_targets(tools).await
            } else {
                Vec::new()
            }
        },
        store.list_devices(),
    );
    let mut items = Vec::with_capacity(ios_items.len() + android_items.len());
    items.extend(ios_items);
    items.extend(android_items);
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
        "baguette": tools.baguette_bin(), "adb": tools.adb_bin(), "xcrun": tools.xcrun_bin(), "emulator": tools.emulator_bin()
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

pub(super) struct DeviceSession {
    pub(super) platform: String,
    pub(super) device_key: String,
    pub(super) udid_or_serial: String,
    pub(super) screen_w: f64,
    pub(super) screen_h: f64,
    pub(super) booted_by_us: bool,
    pub(super) child_pgid: i32,
    pub(super) tools: MobileToolBins,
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

pub(super) async fn ios_screen_size(udid: &str, tools: &MobileToolBins) -> (f64, f64) {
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
    let (code, out, _, _) = run_tool(&tools.adb_bin(), &svec(&["devices"]), 5_000).await;
    if code != 0 {
        return 5560;
    }
    let mut occupied = std::collections::HashSet::new();
    for line in out.lines().skip(1) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('*') {
            continue;
        }
        if let Some(serial) = line.split_whitespace().next()
            && let Some(port_str) = serial.strip_prefix("emulator-")
            && let Ok(port) = port_str.parse::<u16>()
        {
            occupied.insert(port);
        }
    }
    for port in (5560u16..5660).step_by(2) {
        if !occupied.contains(&port) {
            return port;
        }
    }
    5680
}

pub(super) async fn acquire_session(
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
                        let emu = tools.emulator_bin();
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

pub(super) async fn cleanup_session(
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
        let (c, _, e, _) = run_tool(&tools.emulator_bin(), &svec(&["-list-avds"]), 10_000).await;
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::hub::Hub;
    use std::path::Path;
    use std::sync::Arc;

    fn write_exec_script(path: &Path, content: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, content).unwrap();
        let mut perms = std::fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).unwrap();
    }

    async fn test_store(dir: &Path) -> Store {
        let db = Db::open(&dir.join("test.db")).await.unwrap();
        Store::new(db, Arc::new(Hub::new()))
    }

    #[tokio::test]
    async fn list_mobile_devices_runs_probes_and_store_concurrently() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_store(dir.path()).await;

        let fake_xcrun = dir.path().join("fake-xcrun");
        write_exec_script(
            &fake_xcrun,
            r#"#!/bin/sh
sleep 0.3
cat <<'JSON'
{
  "devices": {
    "com.apple.CoreSimulator.SimRuntime.iOS-18-0": [
      { "udid": "IOS-1", "name": "iPhone 16", "state": "Booted" }
    ]
  }
}
JSON
"#,
        );

        let fake_adb = dir.path().join("fake-adb");
        write_exec_script(
            &fake_adb,
            "#!/bin/sh\nsleep 0.3\nprintf 'List of devices attached\\nemulator-5554\\tdevice product:sdk\\n'\n",
        );

        let fake_emulator = dir.path().join("fake-emulator");
        write_exec_script(
            &fake_emulator,
            "#!/bin/sh\nsleep 0.3\nprintf 'Pixel_9_API_35\\n'\n",
        );

        let tools = MobileToolBins {
            baguette: Some("/fake/baguette".into()),
            xcrun: Some(fake_xcrun.to_string_lossy().into_owned()),
            adb: Some(fake_adb.to_string_lossy().into_owned()),
            emulator: Some(fake_emulator.to_string_lossy().into_owned()),
        };

        let started = Instant::now();
        let resp = list_mobile_devices(&store, None, &tools).await;
        let elapsed = started.elapsed();

        let devices = resp["devices"].as_array().unwrap();
        assert_eq!(devices.len(), 3);
        assert!(
            elapsed < Duration::from_millis(700),
            "expected concurrent 300ms probes to finish well under 900ms sequential sum, took {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn list_mobile_devices_platform_filter_skips_unrelated_probes() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_store(dir.path()).await;

        let xcrun_marker = dir.path().join("xcrun.ran");
        let adb_marker = dir.path().join("adb.ran");
        let emu_marker = dir.path().join("emu.ran");

        let fake_xcrun = dir.path().join("fake-xcrun");
        write_exec_script(
            &fake_xcrun,
            &format!(
                r#"#!/bin/sh
touch "{}"
printf '{{"devices":{{"com.apple.CoreSimulator.SimRuntime.iOS-18-0":[{{"udid":"IOS-1","name":"iPhone 16","state":"Shutdown"}}]}}}}\n'
"#,
                xcrun_marker.display()
            ),
        );

        let fake_adb = dir.path().join("fake-adb");
        write_exec_script(
            &fake_adb,
            &format!(
                "#!/bin/sh\ntouch \"{}\"\nprintf 'List of devices attached\\nemulator-5554\\tdevice\\n'\n",
                adb_marker.display()
            ),
        );

        let fake_emulator = dir.path().join("fake-emulator");
        write_exec_script(
            &fake_emulator,
            &format!(
                "#!/bin/sh\ntouch \"{}\"\nprintf 'Pixel_9\\n'\n",
                emu_marker.display()
            ),
        );

        let tools = MobileToolBins {
            baguette: None,
            xcrun: Some(fake_xcrun.to_string_lossy().into_owned()),
            adb: Some(fake_adb.to_string_lossy().into_owned()),
            emulator: Some(fake_emulator.to_string_lossy().into_owned()),
        };

        let ios_resp = list_mobile_devices(&store, Some("ios"), &tools).await;
        assert_eq!(ios_resp["devices"].as_array().unwrap().len(), 1);
        assert_eq!(ios_resp["devices"][0]["platform"], "ios");
        assert!(xcrun_marker.exists(), "xcrun should run for platform=ios");
        assert!(!adb_marker.exists(), "adb must not run for platform=ios");
        assert!(
            !emu_marker.exists(),
            "emulator must not run for platform=ios"
        );

        std::fs::remove_file(&xcrun_marker).unwrap();

        let android_resp = list_mobile_devices(&store, Some("android"), &tools).await;
        assert_eq!(android_resp["devices"].as_array().unwrap().len(), 2);
        assert!(
            !xcrun_marker.exists(),
            "xcrun must not run for platform=android"
        );
        assert!(adb_marker.exists(), "adb should run for platform=android");
        assert!(
            emu_marker.exists(),
            "emulator should run for platform=android"
        );
    }

    #[tokio::test]
    async fn list_mobile_devices_preserves_json_contract_order_and_lease_annotations() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_store(dir.path()).await;

        store
            .acquire_device("ios:IOS-ACTIVE", "task-active", 60_000)
            .await
            .unwrap();
        store
            .acquire_device("android:emulator-5554", "task-expired", -1_000)
            .await
            .unwrap();
        store
            .acquire_device("android-avd:Pixel_9", "task-avd", 60_000)
            .await
            .unwrap();

        let fake_xcrun = dir.path().join("fake-xcrun");
        write_exec_script(
            &fake_xcrun,
            r#"#!/bin/sh
cat <<'JSON'
{
  "devices": {
    "com.apple.CoreSimulator.SimRuntime.iOS-18-0": [
      { "udid": "IOS-ACTIVE", "name": "iPhone Active", "state": "Booted" }
    ],
    "com.apple.CoreSimulator.SimRuntime.iOS-17-5": [
      { "udid": "IOS-FREE", "name": "iPhone Free", "state": "Shutdown" }
    ]
  }
}
JSON
"#,
        );

        let fake_adb = dir.path().join("fake-adb");
        write_exec_script(
            &fake_adb,
            "#!/bin/sh\nprintf 'List of devices attached\\nemulator-5554\\tdevice\\noffline-dev\\toffline\\n'\n",
        );

        let fake_emulator = dir.path().join("fake-emulator");
        write_exec_script(
            &fake_emulator,
            "#!/bin/sh\nprintf 'INFO | ignore me\\nPixel_9\\nPixel_10\\n'\n",
        );

        let tools = MobileToolBins {
            baguette: Some("/bin/fake-baguette".into()),
            xcrun: Some(fake_xcrun.to_string_lossy().into_owned()),
            adb: Some(fake_adb.to_string_lossy().into_owned()),
            emulator: Some(fake_emulator.to_string_lossy().into_owned()),
        };

        let resp = list_mobile_devices(&store, None, &tools).await;
        let devices = resp["devices"].as_array().unwrap();
        assert_eq!(devices.len(), 5);

        // iOS runtimes sorted (17-5 before 18-0), then ADB running devices, then AVDs in order
        assert_eq!(devices[0]["id"], "IOS-FREE");
        assert_eq!(devices[0]["platform"], "ios");
        assert_eq!(devices[0]["leaseKey"], "ios:IOS-FREE");
        assert_eq!(devices[0]["leaseState"], "free");
        assert!(devices[0].get("holderTaskId").is_none());

        assert_eq!(devices[1]["id"], "IOS-ACTIVE");
        assert_eq!(devices[1]["platform"], "ios");
        assert_eq!(devices[1]["leaseKey"], "ios:IOS-ACTIVE");
        assert_eq!(devices[1]["leaseState"], "leased");
        assert_eq!(devices[1]["holderTaskId"], "task-active");

        assert_eq!(devices[2]["id"], "android:emulator-5554");
        assert_eq!(devices[2]["platform"], "android");
        assert_eq!(devices[2]["leaseKey"], "android:emulator-5554");
        assert_eq!(devices[2]["leaseState"], "free");
        assert!(devices[2].get("holderTaskId").is_none());

        assert_eq!(devices[3]["id"], "avd:Pixel_9");
        assert_eq!(devices[3]["avdName"], "Pixel_9");
        assert_eq!(devices[3]["leaseKey"], "android-avd:Pixel_9");
        assert_eq!(devices[3]["leaseState"], "leased");
        assert_eq!(devices[3]["holderTaskId"], "task-avd");

        assert_eq!(devices[4]["id"], "avd:Pixel_10");
        assert_eq!(devices[4]["avdName"], "Pixel_10");
        assert_eq!(devices[4]["leaseKey"], "android-avd:Pixel_10");
        assert_eq!(devices[4]["leaseState"], "free");
        assert!(devices[4].get("holderTaskId").is_none());

        assert_eq!(resp["tools"]["baguette"], "/bin/fake-baguette");
        assert_eq!(
            resp["tools"]["xcrun"],
            fake_xcrun.to_string_lossy().as_ref()
        );
        assert_eq!(resp["tools"]["adb"], fake_adb.to_string_lossy().as_ref());
        assert_eq!(
            resp["tools"]["emulator"],
            fake_emulator.to_string_lossy().as_ref()
        );
    }

    #[tokio::test]
    async fn free_emulator_port_single_pass_scan_and_fallbacks() {
        let dir = tempfile::tempdir().unwrap();
        let count_file = dir.path().join("adb.count");
        let fake_adb = dir.path().join("fake-adb");

        let run_case = |output_lines: &str, exit_code: i32| {
            let count_file = count_file.clone();
            let fake_adb = fake_adb.clone();
            let output_lines = output_lines.to_string();
            async move {
                let _ = std::fs::remove_file(&count_file);
                write_exec_script(
                    &fake_adb,
                    &format!(
                        "#!/bin/sh\necho 1 >> \"{}\"\ncat <<'EOF'\n{}\nEOF\nexit {}\n",
                        count_file.display(),
                        output_lines,
                        exit_code
                    ),
                );
                let tools = MobileToolBins {
                    adb: Some(fake_adb.to_string_lossy().into_owned()),
                    ..Default::default()
                };
                let port = free_emulator_port(&tools).await;
                let calls = std::fs::read_to_string(&count_file)
                    .unwrap_or_default()
                    .lines()
                    .count();
                (port, calls)
            }
        };

        // K = 0 occupied ports -> 5560, 1 adb call
        let (port, calls) = run_case("List of devices attached", 0).await;
        assert_eq!(port, 5560);
        assert_eq!(calls, 1);

        // K = 10 occupied ports (5560..=5578, including offline and non-matching prefix 55800) -> 5580, 1 adb call
        let mut k10 = String::from("List of devices attached\n* daemon started successfully");
        for p in (5560..5580).step_by(2) {
            let state = if p == 5560 { "offline" } else { "device" };
            k10.push_str(&format!("\nemulator-{p}\t{state}"));
        }
        k10.push_str("\nemulator-55800\tdevice");
        let (port, calls) = run_case(&k10, 0).await;
        assert_eq!(port, 5580);
        assert_eq!(calls, 1);

        // K = 50 occupied ports (all even ports in 5560..5660) -> 5680, 1 adb call
        let mut k50 = String::from("List of devices attached");
        for p in (5560..5660).step_by(2) {
            k50.push_str(&format!("\nemulator-{p}\tdevice"));
        }
        let (port, calls) = run_case(&k50, 0).await;
        assert_eq!(port, 5680);
        assert_eq!(calls, 1);

        // Non-zero adb exit -> fallback to 5560, 1 adb call
        let (port, calls) = run_case("adb server error", 1).await;
        assert_eq!(port, 5560);
        assert_eq!(calls, 1);
    }
}
