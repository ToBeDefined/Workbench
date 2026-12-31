use super::MobileVerifySpec;
use super::tools::{
    MobileToolBins, emulator_bin, run_tool, svec, validate_android_avd, validate_android_serial,
    validate_ios_udid,
};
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
                validate_ios_udid(&udid)?;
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

                if let Some(raw_dev) = spec
                    .device_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Some(s) = raw_dev.strip_prefix("android:") {
                        validate_android_serial(s)?;
                    } else if let Some(a) = raw_dev.strip_prefix("avd:") {
                        validate_android_avd(a)?;
                    } else {
                        validate_android_serial(raw_dev)?;
                    }
                }
                if let Some(raw_avd) = spec
                    .avd_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let a = raw_avd.strip_prefix("avd:").unwrap_or(raw_avd);
                    validate_android_avd(a)?;
                }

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
                        validate_android_serial(s)?;
                        if !targets
                            .iter()
                            .any(|t| t.get("serial").and_then(Value::as_str) == Some(s))
                        {
                            return Err(format!("找不到指定的 Android 设备: {}", want));
                        }
                        chosen_serial = Some(s.to_string());
                    } else if let Some(a) = want.strip_prefix("avd:") {
                        validate_android_avd(a)?;
                        if !targets
                            .iter()
                            .any(|t| t.get("avdName").and_then(Value::as_str) == Some(a))
                        {
                            return Err(format!("找不到指定的 Android AVD: {}", want));
                        }
                        chosen_avd = Some(a.to_string());
                    } else if targets
                        .iter()
                        .any(|t| t.get("serial").and_then(Value::as_str) == Some(want))
                    {
                        validate_android_serial(want)?;
                        chosen_serial = Some(want.to_string());
                    } else if targets
                        .iter()
                        .any(|t| t.get("avdName").and_then(Value::as_str) == Some(want))
                    {
                        validate_android_avd(want)?;
                        chosen_avd = Some(want.to_string());
                    } else {
                        return Err(format!("找不到指定的 Android 设备或 AVD: {}", want));
                    }
                } else {
                    // Prefer already running free emulator/device, else first AVD (headless boot)
                    for t in targets.iter().filter(|t| t.get("serial").is_some()) {
                        let k = lease_key_for(t);
                        let serial = t.get("serial").and_then(Value::as_str).unwrap_or("");
                        if free_key(&k) && validate_android_serial(serial).is_ok() {
                            chosen_serial = Some(serial.to_string());
                            break;
                        }
                    }
                    if chosen_serial.is_none() {
                        for t in targets.iter().filter(|t| t.get("avdName").is_some()) {
                            let k = lease_key_for(t);
                            let avd = t.get("avdName").and_then(Value::as_str).unwrap_or("");
                            if free_key(&k) && validate_android_avd(avd).is_ok() {
                                chosen_avd = Some(avd.to_string());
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
        validate_ios_udid(udid).map_err(RpcError::invalid)?;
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
        validate_android_avd(avd).map_err(RpcError::invalid)?;
        Err(RpcError::invalid(
            "shut down Android emulator by its serial (android:emulator-XXXX)",
        ))
    } else if let Some(serial) = device_key.strip_prefix("android:") {
        validate_android_serial(serial).map_err(RpcError::invalid)?;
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
        validate_ios_udid(udid).map_err(RpcError::invalid)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn boot_and_shutdown_reject_leading_dash_device_keys() {
        let tools = MobileToolBins {
            baguette: Some("/nonexistent/baguette".into()),
            xcrun: Some("/nonexistent/xcrun".into()),
            adb: Some("/nonexistent/adb".into()),
        };

        for bad in [
            "ios:-H",
            "ios:--help",
            "ios:",
            "ios:UDID;id",
            "android:-H",
            "android:--help",
            "android:",
            "android:emulator-5554;id",
            "android-avd:-H",
            "android-avd:--help",
        ] {
            let err = shutdown_mobile_device(bad, &tools)
                .await
                .expect_err(&format!("shutdown must reject {}", bad));
            assert_eq!(err.code, "INVALID_INPUT", "bad={}", bad);
        }

        for bad in ["ios:-H", "ios:--help", "ios:", "ios:UDID;id"] {
            let err = boot_mobile_device(bad, &tools)
                .await
                .expect_err(&format!("boot must reject {}", bad));
            assert_eq!(err.code, "INVALID_INPUT", "bad={}", bad);
        }
    }
}
