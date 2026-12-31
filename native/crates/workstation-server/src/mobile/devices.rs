use super::MobileVerifySpec;
use super::ports::{MobileCommandRunner, MobileContext, run_tool_with};
use super::tools::{
    MobileToolBins, emulator_bin_with, svec, validate_android_avd, validate_android_serial,
    validate_ios_udid,
};
use crate::store::Store;
use crate::types::{DeviceLease, RpcError, RpcResult};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

pub(super) fn parse_ios_simulators_json(out: &str) -> Vec<Value> {
    let Ok(v) = serde_json::from_str::<Value>(out) else {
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
                    items.push(json!({
                        "id": udid,
                        "udid": udid,
                        "name": name,
                        "platform": "ios",
                        "runtime": pretty_rt,
                        "state": state
                    }));
                }
            }
        }
    }
    items
}

pub(super) fn parse_adb_devices_output(out: &str) -> (Vec<Value>, HashSet<String>) {
    let mut out_items = Vec::new();
    let mut running_serials = HashSet::new();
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
            out_items.push(json!({
                "id": format!("android:{}", serial),
                "serial": serial,
                "name": serial,
                "platform": "android",
                "runtime": "ADB device",
                "state": "booted"
            }));
        }
    }
    (out_items, running_serials)
}

pub(super) fn parse_emulator_avds_output(
    out: &str,
    running_serials: &HashSet<String>,
) -> Vec<Value> {
    let mut out_items = Vec::new();
    for l in out.lines() {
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
        out_items.push(json!({
            "id": format!("avd:{}", avd),
            "avdName": avd,
            "name": avd,
            "platform": "android",
            "runtime": "AVD",
            "state": "shutdown"
        }));
    }
    out_items
}

pub(super) fn parse_ios_screen_size_json(out: &str) -> (f64, f64) {
    if let Ok(v) = serde_json::from_str::<Value>(out)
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

pub(super) fn parse_android_screen_size_output(out: &str) -> (f64, f64) {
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

pub async fn list_ios_simulators(tools: &MobileToolBins) -> Vec<Value> {
    list_ios_simulators_with(tools, &MobileContext::system()).await
}

pub(super) async fn list_ios_simulators_with(
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Vec<Value> {
    let (code, out, _, _) = run_tool_with(
        ctx.runner.as_ref(),
        &tools.xcrun_bin_with(ctx.env.as_ref()),
        &svec(&["simctl", "list", "devices", "available", "-j"]),
        20_000,
    )
    .await;
    if code != 0 {
        return Vec::new();
    }
    parse_ios_simulators_json(&out)
}

pub async fn list_android_targets(tools: &MobileToolBins) -> Vec<Value> {
    list_android_targets_with(tools, &MobileContext::system()).await
}

pub(super) async fn list_android_targets_with(
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Vec<Value> {
    let adb = tools.adb_bin_with(ctx.env.as_ref());
    let (code, out, _, _) =
        run_tool_with(ctx.runner.as_ref(), &adb, &svec(&["devices", "-l"]), 10_000).await;
    let (mut out_items, running_serials) = if code == 0 {
        parse_adb_devices_output(&out)
    } else {
        (Vec::new(), HashSet::new())
    };
    let emu = emulator_bin_with(ctx.env.as_ref());
    let (ec, eout, _, _) =
        run_tool_with(ctx.runner.as_ref(), &emu, &svec(&["-list-avds"]), 10_000).await;
    if ec == 0 {
        out_items.extend(parse_emulator_avds_output(&eout, &running_serials));
    }
    out_items
}

pub async fn list_mobile_devices(
    store: &Store,
    platform: Option<&str>,
    tools: &MobileToolBins,
) -> Value {
    list_mobile_devices_with(store, platform, tools, &MobileContext::system()).await
}

pub(super) async fn list_mobile_devices_with(
    store: &Store,
    platform: Option<&str>,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Value {
    let mut items = Vec::new();
    if platform.map(|p| p != "android").unwrap_or(true) {
        items.extend(list_ios_simulators_with(tools, ctx).await);
    }
    if platform.map(|p| p != "ios").unwrap_or(true) {
        items.extend(list_android_targets_with(tools, ctx).await);
    }
    let leases: Vec<DeviceLease> = store.list_devices().await;
    let now = ctx.clock.now_epoch_ms();
    for it in items.iter_mut() {
        let key = lease_key_for(it);
        it["leaseKey"] = json!(key);
        let lease = leases.iter().find(|l| {
            l.device_id == key && l.lease_expires_at.map(|exp| exp > now).unwrap_or(false)
        });
        if let Some(l) = lease {
            it["leaseState"] = json!("leased");
            it["holderTaskId"] = json!(l.holder_task_id);
        } else {
            it["leaseState"] = json!("free");
        }
    }
    json!({
        "devices": items,
        "tools": {
            "baguette": tools.baguette_bin_with(ctx.env.as_ref()),
            "adb": tools.adb_bin_with(ctx.env.as_ref()),
            "xcrun": tools.xcrun_bin_with(ctx.env.as_ref()),
            "emulator": emulator_bin_with(ctx.env.as_ref())
        }
    })
}

pub(super) fn lease_key_for(item: &Value) -> String {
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
    pub(super) runner: Arc<dyn MobileCommandRunner>,
}

impl Drop for DeviceSession {
    fn drop(&mut self) {
        if self.child_pgid > 0 {
            self.runner.kill_process_group(self.child_pgid, true);
            self.child_pgid = 0;
        }
    }
}

pub(super) async fn ios_screen_size(
    udid: &str,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> (f64, f64) {
    let bg = tools.baguette_bin_with(ctx.env.as_ref());
    let (_, out, _, _) = run_tool_with(
        ctx.runner.as_ref(),
        &bg,
        &svec(&["describe-ui", "--udid", udid]),
        15_000,
    )
    .await;
    parse_ios_screen_size_json(&out)
}

async fn is_ios_booted(udid: &str, tools: &MobileToolBins, ctx: &MobileContext) -> bool {
    let sims = list_ios_simulators_with(tools, ctx).await;
    sims.iter().any(|d| {
        d.get("udid").and_then(Value::as_str) == Some(udid)
            && d.get("state").and_then(Value::as_str) == Some("booted")
    })
}

async fn is_android_booted(serial: &str, tools: &MobileToolBins, ctx: &MobileContext) -> bool {
    let adb = tools.adb_bin_with(ctx.env.as_ref());
    let (c, out, _, _) = run_tool_with(
        ctx.runner.as_ref(),
        &adb,
        &svec(&["-s", serial, "shell", "getprop", "sys.boot_completed"]),
        10_000,
    )
    .await;
    c == 0 && out.trim() == "1"
}

async fn free_emulator_port(tools: &MobileToolBins, ctx: &MobileContext) -> u16 {
    let adb = tools.adb_bin_with(ctx.env.as_ref());
    for port in (5560..5660).step_by(2) {
        if !is_android_booted(&format!("emulator-{}", port), tools, ctx).await {
            // Also check serial exists in adb devices even if not fully booted
            let (c, out, _, _) =
                run_tool_with(ctx.runner.as_ref(), &adb, &svec(&["devices"]), 5_000).await;
            if c != 0 || !out.contains(&format!("emulator-{}", port)) {
                return port as u16;
            }
        }
    }
    5680
}

fn is_lease_free(leases: &[DeviceLease], key: &str, task_id: &str, now_epoch_ms: i64) -> bool {
    !leases.iter().any(|l| {
        l.device_id == key
            && l.holder_task_id.as_deref() != Some(task_id)
            && l.lease_expires_at
                .map(|e| e > now_epoch_ms)
                .unwrap_or(false)
    })
}

async fn boot_ios_simulator(
    udid: &str,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Result<(), String> {
    let (bc, _, be, _) = run_tool_with(
        ctx.runner.as_ref(),
        &tools.baguette_bin_with(ctx.env.as_ref()),
        &svec(&["boot", "--udid", udid]),
        90_000,
    )
    .await;
    let xcrun = tools.xcrun_bin_with(ctx.env.as_ref());
    if bc != 0 {
        let (sc, _, se, _) = run_tool_with(
            ctx.runner.as_ref(),
            &xcrun,
            &svec(&["simctl", "boot", udid]),
            60_000,
        )
        .await;
        if sc != 0 {
            return Err(format!("模拟器无头启动失败: {} {}", be, se));
        }
    }
    let _ = run_tool_with(
        ctx.runner.as_ref(),
        &xcrun,
        &svec(&["simctl", "bootstatus", udid, "-b"]),
        120_000,
    )
    .await;
    Ok(())
}

async fn try_acquire_ios_session(
    store: &Store,
    task_id: &str,
    spec: &MobileVerifySpec,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Result<Option<DeviceSession>, String> {
    let sims = list_ios_simulators_with(tools, ctx).await;
    let candidate = if let Some(want) = spec.device_id.as_deref().filter(|s| !s.trim().is_empty()) {
        let found = sims
            .iter()
            .find(|d| {
                d.get("udid").and_then(Value::as_str) == Some(want)
                    || d.get("name").and_then(Value::as_str) == Some(want)
            })
            .cloned();
        if found.is_none() {
            return Err(format!("找不到指定的 iOS 模拟器: {}", want));
        }
        found
    } else {
        let leases = store.list_devices().await;
        let now = ctx.clock.now_epoch_ms();
        let free = |d: &Value| is_lease_free(&leases, &lease_key_for(d), task_id, now);
        // Prefer shutdown sims so we never disturb user's active booted simulators
        let found = sims
            .iter()
            .find(|d| free(d) && d.get("state").and_then(Value::as_str) != Some("booted"))
            .cloned()
            .or_else(|| sims.iter().find(|d| free(d)).cloned());
        if found.is_none() {
            return Err("所有 iOS 模拟器均被其他任务租约占用".into());
        }
        found
    };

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
        .is_err()
    {
        return Ok(None);
    }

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
            lease_expires_at: Some(ctx.clock.now_epoch_ms() + 45 * 60_000),
        }])
        .await;
    let was_booted = is_ios_booted(&udid, tools, ctx).await;
    if !was_booted && let Err(e) = boot_ios_simulator(&udid, tools, ctx).await {
        let _ = store.release_device(&dkey, task_id).await;
        return Err(e);
    }
    let (w, h) = ios_screen_size(&udid, tools, ctx).await;
    Ok(Some(DeviceSession {
        platform: "ios".into(),
        device_key: dkey,
        udid_or_serial: udid,
        screen_w: w,
        screen_h: h,
        booted_by_us: !was_booted,
        child_pgid: 0,
        tools: tools.clone(),
        runner: Arc::clone(&ctx.runner),
    }))
}

pub(super) fn select_android_target(
    targets: &[Value],
    leases: &[DeviceLease],
    task_id: &str,
    spec: &MobileVerifySpec,
    now_epoch_ms: i64,
) -> Result<(Option<String>, Option<String>), String> {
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
            return Ok((Some(s.to_string()), None));
        }
        if let Some(a) = want.strip_prefix("avd:") {
            validate_android_avd(a)?;
            if !targets
                .iter()
                .any(|t| t.get("avdName").and_then(Value::as_str) == Some(a))
            {
                return Err(format!("找不到指定的 Android AVD: {}", want));
            }
            return Ok((None, Some(a.to_string())));
        }
        if targets
            .iter()
            .any(|t| t.get("serial").and_then(Value::as_str) == Some(want))
        {
            validate_android_serial(want)?;
            return Ok((Some(want.to_string()), None));
        }
        if targets
            .iter()
            .any(|t| t.get("avdName").and_then(Value::as_str) == Some(want))
        {
            validate_android_avd(want)?;
            return Ok((None, Some(want.to_string())));
        }
        return Err(format!("找不到指定的 Android 设备或 AVD: {}", want));
    }

    // Prefer already running free emulator/device, else first AVD (headless boot)
    for t in targets.iter().filter(|t| t.get("serial").is_some()) {
        let k = lease_key_for(t);
        let serial = t.get("serial").and_then(Value::as_str).unwrap_or("");
        if is_lease_free(leases, &k, task_id, now_epoch_ms)
            && validate_android_serial(serial).is_ok()
        {
            return Ok((Some(serial.to_string()), None));
        }
    }
    for t in targets.iter().filter(|t| t.get("avdName").is_some()) {
        let k = lease_key_for(t);
        let avd = t.get("avdName").and_then(Value::as_str).unwrap_or("");
        if is_lease_free(leases, &k, task_id, now_epoch_ms) && validate_android_avd(avd).is_ok() {
            return Ok((None, Some(avd.to_string())));
        }
    }
    Ok((None, None))
}

async fn acquire_android_serial_session(
    store: &Store,
    task_id: &str,
    serial: String,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Result<Option<DeviceSession>, String> {
    let dkey = format!("android:{}", serial);
    if store
        .acquire_device(&dkey, task_id, 45 * 60_000)
        .await
        .is_err()
    {
        return Ok(None);
    }
    let _ = store
        .upsert_devices(vec![DeviceLease {
            device_id: dkey.clone(),
            platform: "android".into(),
            name: serial.clone(),
            state: "leased".into(),
            holder_task_id: Some(task_id.into()),
            lease_expires_at: Some(ctx.clock.now_epoch_ms() + 45 * 60_000),
        }])
        .await;
    let was_booted = is_android_booted(&serial, tools, ctx).await;
    if !was_booted {
        let _ = run_tool_with(
            ctx.runner.as_ref(),
            &tools.adb_bin_with(ctx.env.as_ref()),
            &svec(&["-s", &serial, "wait-for-device"]),
            60_000,
        )
        .await;
        if !wait_android_boot(&serial, 90_000, tools, ctx).await {
            let _ = store.release_device(&dkey, task_id).await;
            return Err(format!(
                "Android 设备 {} 未能进入 boot_completed 状态",
                serial
            ));
        }
    }
    let (w, h) = android_screen_size(&serial, tools, ctx).await;
    Ok(Some(DeviceSession {
        platform: "android".into(),
        device_key: dkey,
        udid_or_serial: serial,
        screen_w: w,
        screen_h: h,
        booted_by_us: !was_booted,
        child_pgid: 0,
        tools: tools.clone(),
        runner: Arc::clone(&ctx.runner),
    }))
}

async fn acquire_android_avd_session(
    store: &Store,
    task_id: &str,
    avd: String,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Result<Option<DeviceSession>, String> {
    let dkey = format!("android-avd:{}", avd);
    if store
        .acquire_device(&dkey, task_id, 45 * 60_000)
        .await
        .is_err()
    {
        return Ok(None);
    }
    let _ = store
        .upsert_devices(vec![DeviceLease {
            device_id: dkey.clone(),
            platform: "android".into(),
            name: avd.clone(),
            state: "leased".into(),
            holder_task_id: Some(task_id.into()),
            lease_expires_at: Some(ctx.clock.now_epoch_ms() + 45 * 60_000),
        }])
        .await;
    let port = free_emulator_port(tools, ctx).await;
    let serial = format!("emulator-{}", port);
    let emu = emulator_bin_with(ctx.env.as_ref());
    let port_str = port.to_string();
    let emu_args = svec(&[
        "-avd",
        &avd,
        "-port",
        &port_str,
        "-no-window",
        "-no-audio",
        "-no-boot-anim",
        "-no-snapshot-save",
    ]);
    match ctx.runner.spawn_background(&emu, &emu_args) {
        Ok(pid) => {
            if wait_android_boot(&serial, 150_000, tools, ctx).await {
                let (w, h) = android_screen_size(&serial, tools, ctx).await;
                Ok(Some(DeviceSession {
                    platform: "android".into(),
                    device_key: dkey,
                    udid_or_serial: serial,
                    screen_w: w,
                    screen_h: h,
                    booted_by_us: true,
                    child_pgid: pid,
                    tools: tools.clone(),
                    runner: Arc::clone(&ctx.runner),
                }))
            } else {
                ctx.runner.kill_process_group(pid, true);
                let _ = store.release_device(&dkey, task_id).await;
                Err(format!("无头模拟器 AVD {} 启动超时 (150s)", avd))
            }
        }
        Err(e) => {
            let _ = store.release_device(&dkey, task_id).await;
            Err(format!("无法启动 Android emulator 二进制 ({}): {}", emu, e))
        }
    }
}

async fn try_acquire_android_session(
    store: &Store,
    task_id: &str,
    spec: &MobileVerifySpec,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Result<Option<DeviceSession>, String> {
    let targets = list_android_targets_with(tools, ctx).await;
    let leases = store.list_devices().await;
    let now = ctx.clock.now_epoch_ms();
    let (chosen_serial, chosen_avd) = select_android_target(&targets, &leases, task_id, spec, now)?;
    if let Some(serial) = chosen_serial {
        acquire_android_serial_session(store, task_id, serial, tools, ctx).await
    } else if let Some(avd) = chosen_avd {
        acquire_android_avd_session(store, task_id, avd, tools, ctx).await
    } else {
        Err("未找到可用 Android 设备或 AVD（或全部被租约占用）".into())
    }
}

pub(super) async fn acquire_session_with(
    store: &Store,
    task_id: &str,
    spec: &MobileVerifySpec,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Result<DeviceSession, String> {
    let platform = if spec.platform.starts_with("android") {
        "android"
    } else {
        "ios"
    };
    let deadline = ctx
        .clock
        .deadline_after(spec.lease_wait_ms.unwrap_or(20_000));
    loop {
        let attempt = match platform {
            "ios" => try_acquire_ios_session(store, task_id, spec, tools, ctx).await?,
            _ => try_acquire_android_session(store, task_id, spec, tools, ctx).await?,
        };
        if let Some(sess) = attempt {
            return Ok(sess);
        }
        if ctx.clock.is_past_deadline(deadline) {
            return Err("设备租约等待超时（其他任务正在使用模拟器）".into());
        }
        ctx.clock.sleep(Duration::from_secs(1)).await;
    }
}

async fn wait_android_boot(
    serial: &str,
    timeout_ms: u64,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> bool {
    let adb = tools.adb_bin_with(ctx.env.as_ref());
    let _ = run_tool_with(
        ctx.runner.as_ref(),
        &adb,
        &svec(&["-s", serial, "wait-for-device"]),
        timeout_ms.min(60_000),
    )
    .await;
    let deadline = ctx.clock.deadline_after(timeout_ms);
    while !ctx.clock.is_past_deadline(deadline) {
        if is_android_booted(serial, tools, ctx).await {
            return true;
        }
        ctx.clock.sleep(Duration::from_millis(800)).await;
    }
    false
}

async fn android_screen_size(
    serial: &str,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> (f64, f64) {
    let (_, out, _, _) = run_tool_with(
        ctx.runner.as_ref(),
        &tools.adb_bin_with(ctx.env.as_ref()),
        &svec(&["-s", serial, "shell", "wm", "size"]),
        8_000,
    )
    .await;
    parse_android_screen_size_output(&out)
}

pub(super) async fn cleanup_session(
    store: &Store,
    task_id: &str,
    sess: &mut DeviceSession,
    shutdown_after: bool,
    ctx: &MobileContext,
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
            let _ = run_tool_with(
                ctx.runner.as_ref(),
                &sess.tools.xcrun_bin_with(ctx.env.as_ref()),
                &svec(&["simctl", "shutdown", &sess.udid_or_serial]),
                30_000,
            )
            .await;
        } else {
            let _ = run_tool_with(
                ctx.runner.as_ref(),
                &sess.tools.adb_bin_with(ctx.env.as_ref()),
                &svec(&["-s", &sess.udid_or_serial, "emu", "kill"]),
                10_000,
            )
            .await;
        }
        if sess.child_pgid > 0 {
            ctx.runner.kill_process_group(sess.child_pgid, false);
            sess.child_pgid = 0;
        }
    } else if sess.child_pgid > 0 {
        // Leave emulator process alive (caller requested shutdown_after=false)
        sess.child_pgid = 0;
    }
}

pub async fn shutdown_mobile_device(device_key: &str, tools: &MobileToolBins) -> RpcResult<bool> {
    shutdown_mobile_device_with(device_key, tools, &MobileContext::system()).await
}

pub(super) async fn shutdown_mobile_device_with(
    device_key: &str,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> RpcResult<bool> {
    if let Some(udid) = device_key.strip_prefix("ios:") {
        validate_ios_udid(udid).map_err(RpcError::invalid)?;
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &tools.xcrun_bin_with(ctx.env.as_ref()),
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
        let adb = tools.adb_bin_with(ctx.env.as_ref());
        let (c, _, _e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &adb,
            &svec(&["-s", serial, "emu", "kill"]),
            15_000,
        )
        .await;
        if c != 0 {
            let _ = run_tool_with(
                ctx.runner.as_ref(),
                &adb,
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
    boot_mobile_device_with(device_key, tools, &MobileContext::system()).await
}

pub(super) async fn boot_mobile_device_with(
    device_key: &str,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> RpcResult<bool> {
    if let Some(udid) = device_key.strip_prefix("ios:") {
        validate_ios_udid(udid).map_err(RpcError::invalid)?;
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &tools.baguette_bin_with(ctx.env.as_ref()),
            &svec(&["boot", "--udid", udid]),
            90_000,
        )
        .await;
        let xcrun = tools.xcrun_bin_with(ctx.env.as_ref());
        if c != 0 {
            let _ = run_tool_with(
                ctx.runner.as_ref(),
                &xcrun,
                &svec(&["simctl", "boot", udid]),
                60_000,
            )
            .await;
        }
        let (bc, _, be, _) = run_tool_with(
            ctx.runner.as_ref(),
            &xcrun,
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
