#!/usr/bin/env bash
# Live, headless, zero-model verification of workstation-server's mobile pipeline on REAL iOS and Android devices.
# Never touches pre-booted simulators, never opens Simulator.app or an emulator window, always cleans up.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

REPORT_DIR="${WORKSTATION_LIVE_REPORT_DIR:-/tmp/workstation-live-mobile-report}"
rm -rf "$REPORT_DIR"
mkdir -p "$REPORT_DIR"

TMP="$(mktemp -d /tmp/workstation-livemob-XXXXXX)"
SOCK="$TMP/workstation.sock"
SRV_PID=""
ADB="$HOME/Library/Android/sdk/platform-tools/adb"
EMU="$HOME/Library/Android/sdk/emulator/emulator"
ANDROID_HOME_VAL="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
export ANDROID_HOME="$ANDROID_HOME_VAL"
ANDROID_PORT="5588"
ANDROID_SERIAL="emulator-$ANDROID_PORT"
IOS_UDID=""

cleanup() {
  set +e
  if [ -n "${SRV_PID}" ] && kill -0 "${SRV_PID}" 2>/dev/null; then
    kill -TERM "${SRV_PID}" 2>/dev/null || true
    sleep 0.3
    kill -KILL "${SRV_PID}" 2>/dev/null || true
  fi
  if [ -n "${ANDROID_SERIAL}" ] && [ "${ANDROID_STARTED:-0}" = "1" ]; then
    "$ADB" -s "${ANDROID_SERIAL}" emu kill >/dev/null 2>&1 || true
  fi
  if [ -n "${IOS_UDID}" ]; then
    xcrun simctl shutdown "${IOS_UDID}" >/dev/null 2>&1 || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

echo "==> Building workstation-server (debug) for live verification"
cargo build --locked --manifest-path native/Cargo.toml -p workstation-server --bin workstation-server --bin workstation

# Pick an iOS simulator that is CURRENTLY Shutdown (never touch user's booted simulators)
IOS_UDID="$(python3 - <<'PY'
import json, subprocess
out = subprocess.check_output(["xcrun", "simctl", "list", "devices", "available", "-j"], text=True)
d = json.loads(out)
for rt, devs in sorted(d.get("devices", {}).items()):
    if "iOS" not in rt: continue
    for dev in devs:
        if dev.get("state") == "Shutdown" and "iPhone" in dev.get("name", ""):
            print(dev["udid"])
            raise SystemExit(0)
PY
)"
if [ -z "$IOS_UDID" ]; then
  echo "No Shutdown iPhone simulator available for isolated test" >&2
  exit 1
fi
echo "  selected dedicated Shutdown iOS simulator: $IOS_UDID"

# Ensure target Android port is free
ADB_DEVICES_OUT="$("$ADB" devices)"
ADB_GREP_RC=0
grep -q -- "$ANDROID_SERIAL" <<< "$ADB_DEVICES_OUT" || ADB_GREP_RC=$?
if [ "$ADB_GREP_RC" -eq 0 ]; then
  ANDROID_PORT="5592"
  ANDROID_SERIAL="emulator-$ANDROID_PORT"
elif [ "$ADB_GREP_RC" -ne 1 ]; then
  echo "FAIL: grep failed while checking adb devices output (exit $ADB_GREP_RC)" >&2
  exit "$ADB_GREP_RC"
fi
echo "  dedicated Android emulator serial: $ANDROID_SERIAL"

echo "==> [iOS] Building real minimal UIKit test .app with swiftc"
IOS_DIR="$TMP/ios"
APP="$IOS_DIR/WorkstationMobileToy.app"
mkdir -p "$APP"
cat > "$IOS_DIR/main.swift" <<'SWIFT'
import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    var window: UIWindow?

    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        let w = UIWindow(frame: UIScreen.main.bounds)
        let vc = UIViewController()
        vc.view.backgroundColor = UIColor(red: 0.96, green: 0.97, blue: 0.99, alpha: 1.0)

        let lbl = UILabel(frame: CGRect(x: 24, y: 180, width: w.bounds.width - 48, height: 50))
        lbl.text = "WORKSTATION_IOS_READY_42"
        lbl.textAlignment = .center
        lbl.font = UIFont.boldSystemFont(ofSize: 22)
        lbl.textColor = UIColor(red: 0.06, green: 0.1, blue: 0.18, alpha: 1)
        lbl.isAccessibilityElement = true
        lbl.accessibilityLabel = "WORKSTATION_IOS_READY_42"
        lbl.tag = 101
        vc.view.addSubview(lbl)

        let btn = UIButton(type: .system)
        btn.frame = CGRect(x: 50, y: 270, width: w.bounds.width - 100, height: 52)
        btn.backgroundColor = UIColor(red: 0.18, green: 0.75, blue: 0.62, alpha: 1)
        btn.setTitle("WORKSTATION_TAP_BTN", for: .normal)
        btn.setTitleColor(.white, for: .normal)
        btn.titleLabel?.font = UIFont.boldSystemFont(ofSize: 18)
        btn.layer.cornerRadius = 10
        btn.accessibilityLabel = "WORKSTATION_TAP_BTN"
        btn.addTarget(self, action: #selector(onTap), for: .touchUpInside)
        vc.view.addSubview(btn)

        w.rootViewController = vc
        w.makeKeyAndVisible()
        window = w
        return true
    }

    @objc private func onTap() {
        guard let lbl = window?.rootViewController?.view.viewWithTag(101) as? UILabel else { return }
        lbl.text = "WORKSTATION_IOS_TAPPED_OK"
        lbl.accessibilityLabel = "WORKSTATION_IOS_TAPPED_OK"
        lbl.textColor = UIColor(red: 0.05, green: 0.55, blue: 0.35, alpha: 1)
    }
}
SWIFT
SDK="$(xcrun --sdk iphonesimulator --show-sdk-path)"
xcrun swiftc -target arm64-apple-ios16.0-simulator -sdk "$SDK" -parse-as-library \
  -framework UIKit -framework Foundation -emit-executable "$IOS_DIR/main.swift" -o "$APP/WorkstationMobileToy"
cat > "$APP/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>com.workstation.mobileverify.ios</string>
  <key>CFBundleName</key><string>WorkstationMobileToy</string>
  <key>CFBundleDisplayName</key><string>WorkstationMobileToy</string>
  <key>CFBundleExecutable</key><string>WorkstationMobileToy</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>MinimumOSVersion</key><string>16.0</string>
</dict>
</plist>
PLIST
codesign --force --sign - --timestamp=none "$APP"
echo "  iOS .app built and ad-hoc signed: $(du -sh "$APP" | cut -f1)"

echo "==> [Android] Building real signed debug APK with aapt2/javac/d8/zipalign/apksigner"
AND_DIR="$TMP/and"
mkdir -p "$AND_DIR/src/com/workstation/andverify" "$AND_DIR/res/values" "$AND_DIR/gen" "$AND_DIR/classes" "$AND_DIR/dex"
cat > "$AND_DIR/AndroidManifest.xml" <<'XML'
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="com.workstation.andverify">
  <application android:label="WorkstationVerify" android:theme="@android:style/Theme.Material.Light.NoActionBar">
    <activity android:name=".MainActivity" android:exported="true">
      <intent-filter>
        <action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" />
      </intent-filter>
    </activity>
  </application>
</manifest>
XML
cat > "$AND_DIR/res/values/strings.xml" <<'XML'
<resources><string name="app_name">WorkstationVerify</string></resources>
XML
cat > "$AND_DIR/src/com/workstation/andverify/MainActivity.java" <<'JAVA'
package com.workstation.andverify;

import android.app.Activity;
import android.os.Bundle;
import android.graphics.Color;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

public class MainActivity extends Activity {
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setGravity(Gravity.CENTER_HORIZONTAL);
        root.setPadding(48, 160, 48, 48);
        root.setBackgroundColor(Color.rgb(245, 248, 252));

        final TextView tv = new TextView(this);
        tv.setText("WORKSTATION_ANDROID_READY");
        tv.setTextSize(22);
        tv.setTextColor(Color.rgb(20, 35, 60));
        tv.setPadding(0, 40, 0, 40);
        root.addView(tv);

        Button btn = new Button(this);
        btn.setText("WORKSTATION_ANDROID_BTN");
        btn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                tv.setText("WORKSTATION_ANDROID_TAPPED_OK");
                tv.setTextColor(Color.rgb(10, 140, 90));
            }
        });
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        root.addView(btn, lp);
        setContentView(root);
    }
}
JAVA
BT_DIR="$(find "$ANDROID_HOME/build-tools" -mindepth 1 -maxdepth 1 -type d | sort | tail -1)"
ANDROID_JAR="$(find "$ANDROID_HOME/platforms" -mindepth 1 -maxdepth 1 -type d -name 'android-*' | sort | tail -1)/android.jar"
JAVAC="$(/usr/libexec/java_home)/bin/javac"
KEYTOOL="$(/usr/libexec/java_home)/bin/keytool"

"$BT_DIR/aapt2" compile --dir "$AND_DIR/res" -o "$AND_DIR/res.zip"
"$BT_DIR/aapt2" link -o "$AND_DIR/unsigned.apk" -I "$ANDROID_JAR" --manifest "$AND_DIR/AndroidManifest.xml" \
  -R "$AND_DIR/res.zip" --auto-add-overlay --java "$AND_DIR/gen" --min-sdk-version 24 --target-sdk-version 34
find "$AND_DIR/src" "$AND_DIR/gen" -name '*.java' > "$AND_DIR/sources.txt"
"$JAVAC" --release 11 -encoding UTF-8 -classpath "$ANDROID_JAR" -d "$AND_DIR/classes" @"$AND_DIR/sources.txt"
find "$AND_DIR/classes" -name '*.class' > "$AND_DIR/classfiles.txt"
(cd "$AND_DIR/classes" && find . -name '*.class' | sed 's|^\./||' > "$AND_DIR/classfiles_rel.txt")
(cd "$AND_DIR/classes" && xargs "$BT_DIR/d8" --lib "$ANDROID_JAR" --output "$AND_DIR/dex" < "$AND_DIR/classfiles_rel.txt")
python3 - "$AND_DIR/unsigned.apk" "$AND_DIR/dex/classes.dex" "$AND_DIR/withdex.apk" <<'PY'
import sys, zipfile
src, dex, out = sys.argv[1], sys.argv[2], sys.argv[3]
with zipfile.ZipFile(src, "r") as zin, zipfile.ZipFile(out, "w") as zout:
    for item in zin.infolist():
        zout.writestr(item, zin.read(item.filename))
    zout.write(dex, "classes.dex")
PY
"$BT_DIR/zipalign" -f 4 "$AND_DIR/withdex.apk" "$AND_DIR/aligned.apk"
KS="$AND_DIR/debug.keystore"
"$KEYTOOL" -genkeypair -alias androiddebugkey -keystore "$KS" -storepass android -keypass android \
  -dname "CN=Android Debug" -keyalg RSA -keysize 2048 -validity 10000 >/dev/null 2>&1
APK="$AND_DIR/app-debug-signed.apk"
"$BT_DIR/apksigner" sign --ks "$KS" --ks-pass pass:android --key-pass pass:android --out "$APK" "$AND_DIR/aligned.apk"
"$BT_DIR/apksigner" verify "$APK"
echo "  Android signed APK built and verified: $(du -sh "$APK" | cut -f1)"

echo "==> Starting isolated temporary workstation-server (no agents/LLM launched)"
mkdir -p "$TMP/home" "$TMP/work"
"$REPO/native/target/debug/workstation-server" serve --home "$TMP/home" --socket "$SOCK" --omp-bin /bin/true >"$TMP/srv.out" 2>"$TMP/srv.err" &
SRV_PID=$!
for _ in $(seq 1 50); do
  grep -q "WORKSTATION_SERVER_READY" "$TMP/srv.err" 2>/dev/null && break
  sleep 0.1
done
grep -q "WORKSTATION_SERVER_READY" "$TMP/srv.err"

echo "==> Running REAL iOS pipeline via workstation-server mobile.verify RPC (boot, install, launch, assert, tap, assert, screenshots)"
python3 - "$SOCK" "$IOS_UDID" "$APP" "$REPORT_DIR" <<'PY'
import json, socket, sys, shutil

sock_path, udid, app, report = sys.argv[1:5]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(300)
s.connect(sock_path)
f = s.makefile("rwb", buffering=0)
req = {
    "id": "ios-live-1", "method": "mobile.verify",
    "params": {
        "background": False, "cwd": "/tmp",
        "spec": {
            "platform": "ios", "deviceId": udid, "appPath": app,
            "bundleId": "com.workstation.mobileverify.ios", "skipBuild": True,
            "shutdownAfter": True,
            "steps": [
                {"action": "assert_text", "text": "WORKSTATION_IOS_READY_42", "timeoutMs": 20000},
                {"action": "screenshot", "label": "ios_initial"},
                {"action": "tap_text", "text": "WORKSTATION_TAP_BTN"},
                {"action": "assert_text", "text": "WORKSTATION_IOS_TAPPED_OK", "timeoutMs": 15000},
                {"action": "screenshot", "label": "ios_after_tap"}
            ]
        }
    }
}
f.write((json.dumps(req, ensure_ascii=False) + "\n").encode())
buf = b""
while b"\n" not in buf:
    chunk = s.recv(65536)
    if not chunk: raise SystemExit("server closed connection before response")
    buf += chunk
resp = json.loads(buf.split(b"\n")[0])
open(f"{report}/ios-verify-result.json", "w").write(json.dumps(resp, ensure_ascii=False, indent=2))
r = resp.get("result", {})
print("  iOS result:", r.get("status"), "| device:", r.get("deviceId"), "| durationMs:", r.get("durationMs"))
print("  summary:", r.get("summary", "")[:200])
if not r.get("passed"):
    print(json.dumps(r, ensure_ascii=False, indent=2)[:3000])
    raise SystemExit("REAL iOS mobile verification FAILED")
for i, p in enumerate(r.get("screenshots", [])):
    shutil.copy2(p, f"{report}/ios-screenshot-{i}.png")
s.close()
PY

echo "==> Booting REAL headless Android emulator ($ANDROID_SERIAL, -no-window) for Android pipeline"
# -no-window guarantees no emulator GUI window ever appears on the user's screen
ANDROID_HOME="$ANDROID_HOME_VAL" "$EMU" -avd Pixel_10_Pro_XL -port "$ANDROID_PORT" \
  -no-window -no-audio -no-boot-anim -no-snapshot-save \
  >"$TMP/emu.out" 2>"$TMP/emu.err" &
export ANDROID_STARTED=1

# Wait for boot_completed via script-independent check (mobile.verify also ensures boot when already running serial)
ANDROID_OK=0
for _ in $(seq 1 150); do
  V="$("$ADB" -s "$ANDROID_SERIAL" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r' || true)"
  if [ "$V" = "1" ]; then ANDROID_OK=1; break; fi
  sleep 1
done
if [ "$ANDROID_OK" != "1" ]; then
  echo "Android headless emulator failed to boot within 150s" >&2
  tail -30 "$TMP/emu.err" >&2 || true
  exit 1
fi
echo "  Android headless emulator boot_completed=1 (serial $ANDROID_SERIAL)"

echo "==> Running REAL Android pipeline via workstation-server mobile.verify RPC (install, launch, assert, tap, assert, screenshots)"
python3 - "$SOCK" "$ANDROID_SERIAL" "$APK" "$REPORT_DIR" <<'PY'
import json, socket, sys, shutil

sock_path, serial, apk, report = sys.argv[1:5]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(300)
s.connect(sock_path)
f = s.makefile("rwb", buffering=0)
req = {
    "id": "and-live-1", "method": "mobile.verify",
    "params": {
        "background": False, "cwd": "/tmp",
        "spec": {
            "platform": "android", "deviceId": serial, "apkPath": apk,
            "packageName": "com.workstation.andverify", "skipBuild": True,
            "shutdownAfter": False,
            "steps": [
                {"action": "assert_text", "text": "WORKSTATION_ANDROID_READY", "timeoutMs": 30000},
                {"action": "screenshot", "label": "android_initial"},
                {"action": "tap_text", "text": "WORKSTATION_ANDROID_BTN"},
                {"action": "assert_text", "text": "WORKSTATION_ANDROID_TAPPED_OK", "timeoutMs": 15000},
                {"action": "screenshot", "label": "android_after_tap"}
            ]
        }
    }
}
f.write((json.dumps(req, ensure_ascii=False) + "\n").encode())
buf = b""
while b"\n" not in buf:
    chunk = s.recv(65536)
    if not chunk: raise SystemExit("server closed connection before response")
    buf += chunk
resp = json.loads(buf.split(b"\n")[0])
open(f"{report}/android-verify-result.json", "w").write(json.dumps(resp, ensure_ascii=False, indent=2))
r = resp.get("result", {})
print("  Android result:", r.get("status"), "| device:", r.get("deviceId"), "| durationMs:", r.get("durationMs"))
print("  summary:", r.get("summary", "")[:200])
if not r.get("passed"):
    print(json.dumps(r, ensure_ascii=False, indent=2)[:3000])
    raise SystemExit("REAL Android mobile verification FAILED")
for i, p in enumerate(r.get("screenshots", [])):
    shutil.copy2(p, f"{report}/android-screenshot-{i}.png")
s.close()
PY

echo "ALL_LIVE_MOBILE_VERIFICATION_PASSED (report dir: $REPORT_DIR)"
