use super::MobileStep;
use super::devices::{DeviceSession, ios_screen_size};
use super::tools::{MobileToolBins, i_str, png_ok, run_tool, run_tool_raw, svec};
use crate::types::truncate_chars;
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

pub(super) async fn take_screenshot(
    sess: &DeviceSession,
    out_path: &Path,
) -> Result<String, String> {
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

pub(super) async fn ui_text_haystack(sess: &DeviceSession) -> String {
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

pub(super) async fn android_ui_nodes(
    serial: &str,
    tools: &MobileToolBins,
) -> Vec<(String, String, i64, i64)> {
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

pub(super) async fn step_result_error_screenshot(
    sess: &DeviceSession,
    dir: &Path,
    idx: usize,
) -> Option<String> {
    let p = dir.join(format!("failure-step-{}.png", idx));
    take_screenshot(sess, &p).await.ok()
}

pub(super) fn text_label(st: &MobileStep, def: &str) -> String {
    st.label
        .clone()
        .or_else(|| st.text.clone())
        .unwrap_or_else(|| def.to_string())
}

pub(super) async fn poll_text(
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

pub(super) async fn ios_tap_point(
    sess: &DeviceSession,
    x: f64,
    y: f64,
) -> (bool, String, Option<String>) {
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

pub(super) async fn ios_find_label_point(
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
