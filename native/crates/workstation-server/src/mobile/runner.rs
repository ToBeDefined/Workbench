use super::build::{build_android_apk, build_ios_app, read_ios_bundle_id};
use super::devices::{DeviceSession, acquire_session_with, cleanup_session};
use super::ports::{MobileContext, run_tool_with};
use super::tools::{MobileToolBins, i_str, safe_name, svec};
use super::ui::{
    android_ui_nodes, ios_find_label_point, ios_tap_point, poll_text, step_result_error_screenshot,
    take_screenshot, text_label, ui_text_haystack,
};
use super::{MobileRunResult, MobileStep, MobileStepResult, MobileVerifySpec, to_value};
use crate::store::Store;
use crate::types::{new_id, truncate_chars};
use serde_json::json;
use std::path::Path;
use std::time::Duration;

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
    run_mobile_verify_with_ctx(
        store,
        task_id,
        cwd,
        spec,
        tools,
        autonomy_profile,
        &MobileContext::system(),
    )
    .await
}

struct RunState {
    platform: String,
    steps_out: Vec<MobileStepResult>,
    screenshots: Vec<String>,
    failure: Option<String>,
    bundle_id: String,
    pkg_name: String,
    activity: Option<String>,
}

fn build_acquire_failure_result(
    run_id: String,
    task_id: &str,
    platform: String,
    spec: &MobileVerifySpec,
    err: &str,
    started_ms: u64,
    ctx: &MobileContext,
) -> MobileRunResult {
    let msg = if err.contains("租约") || err.contains("占用") {
        "移动设备全部占用（infra_busy，未消耗模型预算）"
    } else {
        "移动设备准备失败"
    };
    MobileRunResult {
        id: run_id,
        task_id: task_id.into(),
        platform,
        device_id: spec.device_id.clone().unwrap_or_default(),
        status: if msg.contains("infra_busy") {
            "infra_busy".into()
        } else {
            "failed".into()
        },
        passed: false,
        summary: format!("{}: {}", msg, err),
        steps: Vec::new(),
        screenshots: Vec::new(),
        duration_ms: ctx.clock.elapsed_ms(started_ms),
        created_at: ctx.clock.now_epoch_ms(),
    }
}

async fn run_build_phase(
    cwd: &Path,
    art_dir: &Path,
    sess: &DeviceSession,
    spec: &mut MobileVerifySpec,
    autonomy_profile: &str,
    state: &mut RunState,
    ctx: &MobileContext,
) {
    if spec.skip_build.unwrap_or(false) {
        return;
    }
    let build_start = ctx.clock.now_monotonic_ms();
    if let Some(bc) = spec
        .build_command
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let r = ctx
            .runner
            .run_shell_with_policy(bc, cwd, 15 * 60_000, autonomy_profile)
            .await;
        let passed = r.exit_code == 0 && !r.timed_out;
        state.steps_out.push(MobileStepResult {
            index: state.steps_out.len(),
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
            duration_ms: ctx.clock.elapsed_ms(build_start),
        });
        if !passed {
            state.failure = Some(
                if r.exit_code == 126 && r.stderr.contains("blocked by shell policy") {
                    format!("应用构建命令被安全策略拒绝: {}", r.stderr)
                } else {
                    "应用构建失败（build_command 非零退出）".into()
                },
            );
        }
    } else if state.platform == "ios" && spec.app_path.as_deref().unwrap_or("").is_empty() {
        match build_ios_app(cwd, &sess.udid_or_serial, spec, art_dir, &sess.tools, ctx).await {
            Ok((app_path, bid)) => {
                spec.app_path = Some(app_path);
                if state.bundle_id.is_empty() {
                    state.bundle_id = bid;
                }
                state.steps_out.push(MobileStepResult {
                    index: state.steps_out.len(),
                    action: "build".into(),
                    label: "xcodebuild build".into(),
                    status: "passed".into(),
                    detail: format!(
                        "xcodebuild 构建成功，产物 {}",
                        spec.app_path.as_deref().unwrap_or("")
                    ),
                    screenshot_path: None,
                    duration_ms: ctx.clock.elapsed_ms(build_start),
                });
            }
            Err(e) => {
                state.steps_out.push(MobileStepResult {
                    index: state.steps_out.len(),
                    action: "build".into(),
                    label: "xcodebuild".into(),
                    status: "failed".into(),
                    detail: e.clone(),
                    screenshot_path: None,
                    duration_ms: ctx.clock.elapsed_ms(build_start),
                });
                state.failure = Some(format!("iOS xcodebuild 失败: {}", e));
            }
        }
    } else if state.platform == "android" && spec.apk_path.as_deref().unwrap_or("").is_empty() {
        match build_android_apk(cwd, ctx).await {
            Ok((apk, pkg, act)) => {
                spec.apk_path = Some(apk);
                if state.pkg_name.is_empty() {
                    state.pkg_name = pkg;
                }
                if state.activity.is_none() {
                    state.activity = act;
                }
                state.steps_out.push(MobileStepResult {
                    index: state.steps_out.len(),
                    action: "build".into(),
                    label: "gradlew assembleDebug".into(),
                    status: "passed".into(),
                    detail: format!(
                        "Gradle 构建成功: {}",
                        spec.apk_path.as_deref().unwrap_or("")
                    ),
                    screenshot_path: None,
                    duration_ms: ctx.clock.elapsed_ms(build_start),
                });
            }
            Err(e) => {
                state.steps_out.push(MobileStepResult {
                    index: state.steps_out.len(),
                    action: "build".into(),
                    label: "gradle".into(),
                    status: "failed".into(),
                    detail: e.clone(),
                    screenshot_path: None,
                    duration_ms: ctx.clock.elapsed_ms(build_start),
                });
                state.failure = Some(format!("Android 构建失败: {}", e));
            }
        }
    }
}

async fn run_install_phase(
    sess: &DeviceSession,
    spec: &MobileVerifySpec,
    state: &mut RunState,
    ctx: &MobileContext,
) {
    if state.failure.is_some() || spec.skip_install.unwrap_or(false) {
        return;
    }
    let t0 = ctx.clock.now_monotonic_ms();
    if state.platform == "ios" {
        if let Some(ap) = spec.app_path.as_deref().filter(|p| !p.is_empty()) {
            if state.bundle_id.is_empty() {
                state.bundle_id = read_ios_bundle_id(Path::new(ap), ctx)
                    .await
                    .unwrap_or_default();
            }
            let (c, _, e, _) = run_tool_with(
                ctx.runner.as_ref(),
                &sess.tools.xcrun_bin_with(ctx.env.as_ref()),
                &svec(&["simctl", "install", &sess.udid_or_serial, ap]),
                120_000,
            )
            .await;
            let ok = c == 0;
            if !ok {
                state.failure = Some(format!("simctl install 失败: {}", e));
            }
            state.steps_out.push(MobileStepResult {
                index: state.steps_out.len(),
                action: "install".into(),
                label: ap.into(),
                status: if ok { "passed" } else { "failed" }.into(),
                detail: if ok {
                    "simctl install 成功".into()
                } else {
                    e.clone()
                },
                screenshot_path: None,
                duration_ms: ctx.clock.elapsed_ms(t0),
            });
        }
    } else if let Some(ap) = spec.apk_path.as_deref().filter(|p| !p.is_empty()) {
        let (c, o, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &sess.tools.adb_bin_with(ctx.env.as_ref()),
            &svec(&["-s", &sess.udid_or_serial, "install", "-r", ap]),
            120_000,
        )
        .await;
        let ok = c == 0 && !o.contains("Failure");
        if !ok {
            state.failure = Some(format!("adb install 失败: {}{}", o, e));
        }
        state.steps_out.push(MobileStepResult {
            index: state.steps_out.len(),
            action: "install".into(),
            label: ap.into(),
            status: if ok { "passed" } else { "failed" }.into(),
            detail: if ok {
                "adb install 成功".into()
            } else {
                format!("{}{}", o, e).chars().take(600).collect()
            },
            screenshot_path: None,
            duration_ms: ctx.clock.elapsed_ms(t0),
        });
    }
}

async fn run_launch_phase(
    sess: &DeviceSession,
    spec: &MobileVerifySpec,
    state: &mut RunState,
    ctx: &MobileContext,
) {
    if state.failure.is_some() || spec.skip_launch.unwrap_or(false) {
        return;
    }
    let t0 = ctx.clock.now_monotonic_ms();
    if state.platform == "ios" && !state.bundle_id.is_empty() {
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &sess.tools.baguette_bin_with(ctx.env.as_ref()),
            &svec(&[
                "launch",
                "--udid",
                &sess.udid_or_serial,
                "--bundle-id",
                &state.bundle_id,
                "--relaunch",
            ]),
            30_000,
        )
        .await;
        let mut ok = c == 0;
        if !ok {
            let (c2, _, _, _) = run_tool_with(
                ctx.runner.as_ref(),
                &sess.tools.xcrun_bin_with(ctx.env.as_ref()),
                &svec(&["simctl", "launch", &sess.udid_or_serial, &state.bundle_id]),
                30_000,
            )
            .await;
            ok = c2 == 0;
        }
        if !ok {
            state.failure = Some(format!(
                "启动 iOS 应用失败 (bundleId={}): {}",
                state.bundle_id, e
            ));
        }
        state.steps_out.push(MobileStepResult {
            index: state.steps_out.len(),
            action: "launch".into(),
            label: state.bundle_id.clone(),
            status: if ok { "passed" } else { "failed" }.into(),
            detail: if ok { "应用已启动".into() } else { e },
            screenshot_path: None,
            duration_ms: ctx.clock.elapsed_ms(t0),
        });
    } else if state.platform == "android" && !state.pkg_name.is_empty() {
        let adb = sess.tools.adb_bin_with(ctx.env.as_ref());
        let mut ok = false;
        let mut err = String::new();
        if let Some(act) = state.activity.as_deref().filter(|a| !a.is_empty()) {
            let comp = if act.starts_with('.') {
                format!("{}{}", state.pkg_name, act)
            } else {
                act.to_string()
            };
            let (c, o, e, _) = run_tool_with(
                ctx.runner.as_ref(),
                &adb,
                &svec(&[
                    "-s",
                    &sess.udid_or_serial,
                    "shell",
                    "am",
                    "start",
                    "-n",
                    &format!("{}/{}", state.pkg_name, comp),
                ]),
                20_000,
            )
            .await;
            ok = c == 0 && !o.contains("Error");
            err = format!("{}{}", o, e);
        }
        if !ok {
            let (c, o, e, _) = run_tool_with(
                ctx.runner.as_ref(),
                &adb,
                &svec(&[
                    "-s",
                    &sess.udid_or_serial,
                    "shell",
                    "monkey",
                    "-p",
                    &state.pkg_name,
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
            state.failure = Some(format!(
                "启动 Android 应用失败 (package={}): {}",
                state.pkg_name, err
            ));
        }
        state.steps_out.push(MobileStepResult {
            index: state.steps_out.len(),
            action: "launch".into(),
            label: state.pkg_name.clone(),
            status: if ok { "passed" } else { "failed" }.into(),
            detail: if ok {
                "应用已启动".into()
            } else {
                err.chars().take(500).collect()
            },
            screenshot_path: None,
            duration_ms: ctx.clock.elapsed_ms(t0),
        });
    }
    if state.failure.is_none() {
        ctx.clock.sleep(Duration::from_millis(900)).await;
    }
}

async fn run_steps_phase(
    art_dir: &Path,
    sess: &mut DeviceSession,
    spec: &MobileVerifySpec,
    state: &mut RunState,
    ctx: &MobileContext,
) {
    if state.failure.is_some() {
        return;
    }
    for (i, st) in spec.steps.iter().enumerate() {
        let t0 = ctx.clock.now_monotonic_ms();
        let label = st
            .label
            .clone()
            .or_else(|| st.text.clone())
            .unwrap_or_else(|| format!("步骤 {}", i + 1));
        let (ok, detail, shot) = exec_step(art_dir, i, sess, st, &mut state.screenshots, ctx).await;
        let status = if ok {
            "passed"
        } else if st.optional.unwrap_or(false) {
            "skipped"
        } else {
            "failed"
        };
        if !ok && !st.optional.unwrap_or(false) {
            state.failure = Some(format!("步骤 {}（{}）失败: {}", i + 1, st.action, detail));
        }
        state.steps_out.push(MobileStepResult {
            index: i,
            action: st.action.clone(),
            label,
            status: status.into(),
            detail,
            screenshot_path: shot,
            duration_ms: ctx.clock.elapsed_ms(t0),
        });
        if state.failure.is_some() {
            break;
        }
    }
}

pub(super) async fn run_mobile_verify_with_ctx(
    store: &Store,
    task_id: &str,
    cwd: &Path,
    spec: &MobileVerifySpec,
    tools: &MobileToolBins,
    autonomy_profile: &str,
    ctx: &MobileContext,
) -> MobileRunResult {
    let started_ms = ctx.clock.now_monotonic_ms();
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

    let mut sess = match acquire_session_with(store, task_id, &spec, tools, ctx).await {
        Ok(s) => s,
        Err(e) => {
            let res =
                build_acquire_failure_result(run_id, task_id, platform, &spec, &e, started_ms, ctx);
            persist_run(store, &res).await;
            return res;
        }
    };

    let mut state = RunState {
        platform: platform.clone(),
        steps_out: Vec::new(),
        screenshots: Vec::new(),
        failure: None,
        bundle_id: spec.bundle_id.clone().unwrap_or_default(),
        pkg_name: spec.package_name.clone().unwrap_or_default(),
        activity: spec.activity.clone(),
    };

    run_build_phase(
        cwd,
        &art_dir,
        &sess,
        &mut spec,
        autonomy_profile,
        &mut state,
        ctx,
    )
    .await;
    run_install_phase(&sess, &spec, &mut state, ctx).await;
    run_launch_phase(&sess, &spec, &mut state, ctx).await;
    run_steps_phase(&art_dir, &mut sess, &spec, &mut state, ctx).await;

    // Automatic failure screenshot so evidence is never missing
    if state.failure.is_some()
        && let Some(p) =
            step_result_error_screenshot(&sess, &art_dir, state.steps_out.len(), ctx).await
        && !state.screenshots.contains(&p)
    {
        state.screenshots.push(p);
    }

    let passed = state.failure.is_none();
    let summary = if passed {
        let shots = state.screenshots.len();
        format!(
            "移动端验证通过：{} 平台设备 {}，共 {} 个步骤全部成功，{} 张截图证据。",
            platform,
            sess.udid_or_serial,
            state
                .steps_out
                .iter()
                .filter(|s| s.status == "passed")
                .count(),
            shots
        )
    } else {
        let mut msg = format!(
            "移动端验证未通过：{}",
            state.failure.unwrap_or_else(|| "未知原因".into())
        );
        msg.push_str(&format!(
            "\n证据截图 {} 张（路径随详情提供）。\n当前屏幕可读文本摘要：\n{}",
            state.screenshots.len(),
            truncate_chars(&ui_text_haystack(&sess, ctx).await, 700)
        ));
        msg
    };

    cleanup_session(
        store,
        task_id,
        &mut sess,
        spec.shutdown_after.unwrap_or(true),
        ctx,
    )
    .await;

    let res = MobileRunResult {
        id: run_id,
        task_id: task_id.into(),
        platform,
        device_id: sess.udid_or_serial.clone(),
        status: if passed {
            "passed".into()
        } else {
            "failed".into()
        },
        passed,
        summary,
        steps: state.steps_out,
        screenshots: state.screenshots.clone(),
        duration_ms: ctx.clock.elapsed_ms(started_ms),
        created_at: ctx.clock.now_epoch_ms(),
    };
    persist_run(store, &res).await;
    store
        .append_event(
            Some(task_id.to_string()),
            None,
            "mobile_verify_completed",
            json!({
                "runId": res.id,
                "platform": res.platform,
                "deviceId": res.device_id,
                "passed": res.passed,
                "status": res.status,
                "summary": res.summary,
                "screenshots": res.screenshots,
                "stepCount": res.steps.len()
            }),
        )
        .await
        .ok();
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

async fn exec_tap_text_step(
    sess: &DeviceSession,
    st: &MobileStep,
    text: &str,
    ctx: &MobileContext,
) -> (bool, String, Option<String>) {
    let target = if text.is_empty() {
        st.label.clone().unwrap_or_default()
    } else {
        text.to_string()
    };
    if target.is_empty() {
        return (false, "tap_text 缺少 text/label".into(), None);
    }
    if sess.platform == "ios" {
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &sess.tools.baguette_bin_with(ctx.env.as_ref()),
            &svec(&["tap", "--udid", &sess.udid_or_serial, "--label", &target]),
            20_000,
        )
        .await;
        ctx.clock.sleep(Duration::from_millis(400)).await;
        if c == 0 {
            (true, format!("已按标签点击 '{}'", target), None)
        } else {
            // Fallback: coordinate tap from full tree matching label
            match ios_find_label_point(&sess.udid_or_serial, &target, &sess.tools, ctx).await {
                Some((x, y)) => ios_tap_point(sess, x, y, ctx).await,
                None => (
                    false,
                    format!("找不到可点击元素 '{}'（{}）", target, e),
                    None,
                ),
            }
        }
    } else {
        let nodes = android_ui_nodes(&sess.udid_or_serial, &sess.tools, ctx).await;
        let found = nodes
            .iter()
            .find(|n| n.0.contains(&target) || n.1.contains(&target))
            .map(|n| (n.2, n.3));
        match found {
            Some((cx, cy)) if cx >= 0 && cy >= 0 => {
                let _ = run_tool_with(
                    ctx.runner.as_ref(),
                    &sess.tools.adb_bin_with(ctx.env.as_ref()),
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
                ctx.clock.sleep(Duration::from_millis(500)).await;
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

async fn exec_tap_step(
    sess: &DeviceSession,
    st: &MobileStep,
    ctx: &MobileContext,
) -> (bool, String, Option<String>) {
    let x = st.x.unwrap_or(0.0);
    let y = st.y.unwrap_or(0.0);
    if sess.platform == "ios" {
        ios_tap_point(sess, x, y, ctx).await
    } else {
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &sess.tools.adb_bin_with(ctx.env.as_ref()),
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
        ctx.clock.sleep(Duration::from_millis(400)).await;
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

async fn exec_type_text_step(
    sess: &DeviceSession,
    text: &str,
    ctx: &MobileContext,
) -> (bool, String, Option<String>) {
    if text.is_empty() {
        return (false, "type_text 文本为空".into(), None);
    }
    if sess.platform == "ios" {
        let bg = sess.tools.baguette_bin_with(ctx.env.as_ref());
        if text.is_ascii() {
            let (c, _, e, _) = run_tool_with(
                ctx.runner.as_ref(),
                &bg,
                &svec(&["type", "--udid", &sess.udid_or_serial, "--text", text]),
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
            let (c, _, e, _) = run_tool_with(
                ctx.runner.as_ref(),
                &bg,
                &svec(&[
                    "paste",
                    "--udid",
                    &sess.udid_or_serial,
                    "--text",
                    text,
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
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &sess.tools.adb_bin_with(ctx.env.as_ref()),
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

async fn exec_fill_step(
    sess: &DeviceSession,
    st: &MobileStep,
    text: &str,
    ctx: &MobileContext,
) -> (bool, String, Option<String>) {
    let label = st.label.clone().unwrap_or_default();
    if sess.platform == "ios" {
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &sess.tools.baguette_bin_with(ctx.env.as_ref()),
            &svec(&[
                "fill",
                "--udid",
                &sess.udid_or_serial,
                "--label",
                &label,
                "--text",
                text,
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
        let adb = sess.tools.adb_bin_with(ctx.env.as_ref());
        let nodes = android_ui_nodes(&sess.udid_or_serial, &sess.tools, ctx).await;
        if let Some((cx, cy)) = nodes
            .iter()
            .find(|n| n.0.contains(&label) || n.1.contains(&label))
            .map(|n| (n.2, n.3))
            && cx >= 0
        {
            let _ = run_tool_with(
                ctx.runner.as_ref(),
                &adb,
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
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &adb,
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

async fn exec_swipe_step(
    sess: &DeviceSession,
    st: &MobileStep,
    ctx: &MobileContext,
) -> (bool, String, Option<String>) {
    let x1 = st.x.unwrap_or(sess.screen_w * 0.5);
    let y1 = st.y.unwrap_or(sess.screen_h * 0.7);
    let x2 = st.end_x.unwrap_or(sess.screen_w * 0.5);
    let y2 = st.end_y.unwrap_or(sess.screen_h * 0.3);
    if sess.platform == "ios" {
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &sess.tools.baguette_bin_with(ctx.env.as_ref()),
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
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &sess.tools.adb_bin_with(ctx.env.as_ref()),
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

async fn exec_key_or_button_step(
    sess: &DeviceSession,
    st: &MobileStep,
    action: &str,
    text: &str,
    ctx: &MobileContext,
) -> (bool, String, Option<String>) {
    let k = if text.is_empty() {
        st.label.clone().unwrap_or_else(|| "back".into())
    } else {
        text.to_string()
    };
    if sess.platform == "ios" {
        let bg = sess.tools.baguette_bin_with(ctx.env.as_ref());
        if action == "press_button"
            || k == "home"
            || k == "power"
            || k == "volume-up"
            || k == "volume-down"
        {
            let btn = if k == "back" { "home" } else { k.as_str() };
            let (c, _, e, _) = run_tool_with(
                ctx.runner.as_ref(),
                &bg,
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
            let (c, _, e, _) = run_tool_with(
                ctx.runner.as_ref(),
                &bg,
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
        let (c, _, e, _) = run_tool_with(
            ctx.runner.as_ref(),
            &sess.tools.adb_bin_with(ctx.env.as_ref()),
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

pub(super) async fn exec_step(
    art_dir: &Path,
    idx: usize,
    sess: &mut DeviceSession,
    st: &MobileStep,
    screenshots: &mut Vec<String>,
    ctx: &MobileContext,
) -> (bool, String, Option<String>) {
    let action = st.action.as_str();
    let text = st.text.as_deref().unwrap_or("").to_string();
    let timeout_ms = st.timeout_ms.unwrap_or(8_000).clamp(500, 120_000);

    match action {
        "wait" => {
            if text.is_empty() {
                ctx.clock
                    .sleep(Duration::from_millis(st.ms.unwrap_or(800).min(60_000)))
                    .await;
                return (true, format!("等待 {}ms", st.ms.unwrap_or(800)), None);
            }
            poll_text(sess, &text, true, timeout_ms, ctx).await
        }
        "assert_text" => poll_text(sess, &text, true, timeout_ms, ctx).await,
        "assert_not_text" => poll_text(sess, &text, false, timeout_ms, ctx).await,
        "screenshot" => {
            let fname = format!(
                "step{:02}-{}.png",
                idx + 1,
                safe_name(&text_label(st, "screen"))
            );
            let p = art_dir.join(&fname);
            match take_screenshot(sess, &p, ctx).await {
                Ok(path) => {
                    screenshots.push(path.clone());
                    (true, format!("截图已保存: {}", path), Some(path))
                }
                Err(e) => (false, e, None),
            }
        }
        "tap_text" | "tap_label" => exec_tap_text_step(sess, st, &text, ctx).await,
        "tap" => exec_tap_step(sess, st, ctx).await,
        "type_text" => exec_type_text_step(sess, &text, ctx).await,
        "fill" => exec_fill_step(sess, st, &text, ctx).await,
        "swipe" => exec_swipe_step(sess, st, ctx).await,
        "key" | "press_button" => exec_key_or_button_step(sess, st, action, &text, ctx).await,
        _ => (
            false,
            format!("不支持的移动端步骤 action '{}'", action),
            None,
        ),
    }
}
