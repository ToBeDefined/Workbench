use super::MobileVerifySpec;
use super::ports::{MobileContext, run_tool_with};
use super::tools::{
    MobileToolBinsExt, svec, validate_android_avd, validate_android_serial, validate_ios_udid,
};
use workstation_application::AppError;
use workstation_application::ports::{MobileCommandRunner, MobileDeviceLeaseStore, MobileToolBins};
use workstation_protocol::DeviceLease;

fn invalid_err(msg: impl Into<String>) -> AppError {
    AppError::Infra {
        code: "INVALID_INPUT".into(),
        message: msg.into(),
        retryable: false,
    }
}

fn upstream_err(msg: impl Into<String>) -> AppError {
    AppError::Infra {
        code: "UPSTREAM_ERROR".into(),
        message: msg.into(),
        retryable: false,
    }
}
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
    list_ios_simulators_with(tools, &MobileContext::system_tools_only()).await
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
    list_android_targets_with(tools, &MobileContext::system_tools_only()).await
}

pub(super) async fn list_android_targets_with(
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Vec<Value> {
    let adb = tools.adb_bin_with(ctx.env.as_ref());
    let emu = tools.emulator_bin_with(ctx.env.as_ref());
    let adb_args = svec(&["devices", "-l"]);
    let emu_args = svec(&["-list-avds"]);
    let ((code, out, _, _), (ec, eout, _, _)) = tokio::join!(
        run_tool_with(ctx.runner.as_ref(), &adb, &adb_args, 10_000),
        run_tool_with(ctx.runner.as_ref(), &emu, &emu_args, 10_000),
    );
    let (mut out_items, running_serials) = if code == 0 {
        parse_adb_devices_output(&out)
    } else {
        (Vec::new(), HashSet::new())
    };
    if ec == 0 {
        out_items.extend(parse_emulator_avds_output(&eout, &running_serials));
    }
    out_items
}

pub async fn list_mobile_devices(
    store: &dyn MobileDeviceLeaseStore,
    platform: Option<&str>,
    tools: &MobileToolBins,
    include_tool_paths: bool,
) -> Value {
    list_mobile_devices_with(
        store,
        platform,
        tools,
        include_tool_paths,
        &MobileContext::system_tools_only(),
    )
    .await
}

pub(super) async fn list_mobile_devices_with(
    store: &dyn MobileDeviceLeaseStore,
    platform: Option<&str>,
    tools: &MobileToolBins,
    include_tool_paths: bool,
    ctx: &MobileContext,
) -> Value {
    let want_ios = platform.map(|p| p != "android").unwrap_or(true);
    let want_android = platform.map(|p| p != "ios").unwrap_or(true);
    let (ios_items, android_items, leases): (Vec<Value>, Vec<Value>, Vec<DeviceLease>) = tokio::join!(
        async {
            if want_ios {
                list_ios_simulators_with(tools, ctx).await
            } else {
                Vec::new()
            }
        },
        async {
            if want_android {
                list_android_targets_with(tools, ctx).await
            } else {
                Vec::new()
            }
        },
        store.list_devices(),
    );
    let mut items = Vec::with_capacity(ios_items.len() + android_items.len());
    items.extend(ios_items);
    items.extend(android_items);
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
    let mut resp = json!({ "devices": items });
    if include_tool_paths && let Some(obj) = resp.as_object_mut() {
        obj.insert(
            "tools".into(),
            json!({
                "baguette": tools.baguette_bin_with(ctx.env.as_ref()),
                "adb": tools.adb_bin_with(ctx.env.as_ref()),
                "xcrun": tools.xcrun_bin_with(ctx.env.as_ref()),
                "emulator": tools.emulator_bin_with(ctx.env.as_ref()),
            }),
        );
    }
    resp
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
    let (code, out, _, _) =
        run_tool_with(ctx.runner.as_ref(), &adb, &svec(&["devices"]), 5_000).await;
    if code != 0 {
        return 5560;
    }
    let mut occupied = HashSet::new();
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
    store: &dyn MobileDeviceLeaseStore,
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
    store: &dyn MobileDeviceLeaseStore,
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
    store: &dyn MobileDeviceLeaseStore,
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
    let emu = tools.emulator_bin_with(ctx.env.as_ref());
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
    store: &dyn MobileDeviceLeaseStore,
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
    store: &dyn MobileDeviceLeaseStore,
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
    store: &dyn MobileDeviceLeaseStore,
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

pub async fn shutdown_mobile_device(
    device_key: &str,
    tools: &MobileToolBins,
) -> Result<bool, AppError> {
    shutdown_mobile_device_with(device_key, tools, &MobileContext::system_tools_only()).await
}

pub(super) async fn shutdown_mobile_device_with(
    device_key: &str,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Result<bool, AppError> {
    if let Some(udid) = device_key.strip_prefix("ios:") {
        validate_ios_udid(udid).map_err(invalid_err)?;
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &tools.xcrun_bin_with(ctx.env.as_ref()),
            &svec(&["simctl", "shutdown", udid]),
            30_000,
        )
        .await;
        if c != 0 {
            return Err(upstream_err(format!("simctl shutdown failed: {}", e)));
        }
        Ok(true)
    } else if let Some(avd) = device_key.strip_prefix("android-avd:") {
        validate_android_avd(avd).map_err(invalid_err)?;
        Err(invalid_err(
            "shut down Android emulator by its serial (android:emulator-XXXX)",
        ))
    } else if let Some(serial) = device_key.strip_prefix("android:") {
        validate_android_serial(serial).map_err(invalid_err)?;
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
        Err(invalid_err(
            "invalid deviceKey (expected ios:<udid> or android:<serial>)",
        ))
    }
}

pub async fn boot_mobile_device(
    device_key: &str,
    tools: &MobileToolBins,
) -> Result<bool, AppError> {
    boot_mobile_device_with(device_key, tools, &MobileContext::system_tools_only()).await
}

pub(super) async fn boot_mobile_device_with(
    device_key: &str,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Result<bool, AppError> {
    if let Some(udid) = device_key.strip_prefix("ios:") {
        validate_ios_udid(udid).map_err(invalid_err)?;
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
            return Err(upstream_err(format!("bootstatus failed: {} {}", e, be)));
        }
        Ok(true)
    } else {
        Err(invalid_err(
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
            emulator: None,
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
            assert!(
                matches!(err, AppError::Infra { ref code, .. } if code == "INVALID_INPUT"),
                "bad={}: {:?}",
                bad,
                err
            );
        }

        for bad in ["ios:-H", "ios:--help", "ios:", "ios:UDID;id"] {
            let err = boot_mobile_device(bad, &tools)
                .await
                .expect_err(&format!("boot must reject {}", bad));
            assert!(
                matches!(err, AppError::Infra { ref code, .. } if code == "INVALID_INPUT"),
                "bad={}: {:?}",
                bad,
                err
            );
        }
    }
}

#[cfg(all(test, unix))]
mod unix_tests {
    use super::super::tests::FakeMobileStore;
    use super::*;
    use std::path::Path;
    use std::time::Instant;

    fn write_exec_script(path: &Path, content: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, content).unwrap();
        let mut perms = std::fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).unwrap();
    }

    async fn test_store(dir: &Path) -> FakeMobileStore {
        FakeMobileStore::with_artifacts_dir(dir.join("artifacts"))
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
        let resp = list_mobile_devices(&store, None, &tools, true).await;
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

        let ios_resp = list_mobile_devices(&store, Some("ios"), &tools, true).await;
        assert_eq!(ios_resp["devices"].as_array().unwrap().len(), 1);
        assert_eq!(ios_resp["devices"][0]["platform"], "ios");
        assert!(xcrun_marker.exists(), "xcrun should run for platform=ios");
        assert!(!adb_marker.exists(), "adb must not run for platform=ios");
        assert!(
            !emu_marker.exists(),
            "emulator must not run for platform=ios"
        );

        std::fs::remove_file(&xcrun_marker).unwrap();

        let android_resp = list_mobile_devices(&store, Some("android"), &tools, true).await;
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

        let resp = list_mobile_devices(&store, None, &tools, true).await;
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

        let run_case = |case_id: &str, output_lines: &str, exit_code: i32| {
            let count_file = dir.path().join(format!("adb-{case_id}.count"));
            let fake_adb = dir.path().join(format!("fake-adb-{case_id}"));
            let output_lines = output_lines.to_string();
            async move {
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
                let port = free_emulator_port(&tools, &MobileContext::system_tools_only()).await;
                let calls = std::fs::read_to_string(&count_file)
                    .unwrap_or_default()
                    .lines()
                    .count();
                (port, calls)
            }
        };

        // K = 0 occupied ports -> 5560, 1 adb call
        let (port, calls) = run_case("k0", "List of devices attached", 0).await;
        assert_eq!(port, 5560);
        assert_eq!(calls, 1);

        // K = 10 occupied ports (5560..=5578, including offline and non-matching prefix 55800) -> 5580, 1 adb call
        let mut k10 = String::from("List of devices attached\n* daemon started successfully");
        for p in (5560..5580).step_by(2) {
            let state = if p == 5560 { "offline" } else { "device" };
            k10.push_str(&format!("\nemulator-{p}\t{state}"));
        }
        k10.push_str("\nemulator-55800\tdevice");
        let (port, calls) = run_case("k10", &k10, 0).await;
        assert_eq!(port, 5580);
        assert_eq!(calls, 1);

        // K = 50 occupied ports (all even ports in 5560..5660) -> 5680, 1 adb call
        let mut k50 = String::from("List of devices attached");
        for p in (5560..5660).step_by(2) {
            k50.push_str(&format!("\nemulator-{p}\tdevice"));
        }
        let (port, calls) = run_case("k50", &k50, 0).await;
        assert_eq!(port, 5680);
        assert_eq!(calls, 1);

        // Non-zero adb exit -> fallback to 5560, 1 adb call
        let (port, calls) = run_case("err", "adb server error", 1).await;
        assert_eq!(port, 5560);
        assert_eq!(calls, 1);
    }
}
