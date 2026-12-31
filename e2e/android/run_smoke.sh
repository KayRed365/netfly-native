#!/usr/bin/env bash
# Strict Android emulator smoke: install the real debug APK, launch Tauri,
# verify WebView activity/process survives, capture UI + logcat. No Appium.
set -euo pipefail
TAG="${1:-a1}"
OUT="out/$TAG"
APK="${NETFLY_APK:-netfly-e2e.apk}"
rm -rf "$OUT"
mkdir -p "$OUT"

echo "== Android device =="
adb devices -l
adb get-state

test -s "$APK" || { echo "::error::APK missing: $APK"; exit 1; }
adb install -r "$APK"

adb shell am force-stop ai.netfly.app || true
adb shell monkey -p ai.netfly.app 1
sleep 25

# The emulator must remain connected and the application process must survive.
adb get-state
PID="$(adb shell pidof ai.netfly.app 2>/dev/null | tr -d '\r' || true)"
if [ -z "$PID" ]; then
  adb logcat -d -v time > "$OUT/logcat.txt" || true
  grep -E "FATAL EXCEPTION|Process: ai\.netfly\.app|Fatal signal|SIGSEGV" "$OUT/logcat.txt" | tail -n 60 || true
  echo "::error::Netfly process exited after launch."
  exit 1
fi
echo "Netfly process alive: $PID"

ACTIVITY="$(adb shell dumpsys activity activities | grep -E 'mResumedActivity|topResumedActivity' | grep 'ai.netfly.app' | tail -n 1 || true)"
if [ -z "$ACTIVITY" ]; then
  echo "::error::Netfly is not the resumed Android activity."
  adb shell dumpsys activity activities | tail -n 80 || true
  exit 1
fi
echo "Resumed activity: $ACTIVITY"

WEBVIEW="$(adb shell dumpsys webviewupdate 2>/dev/null | grep -E 'Current WebView package|Current WebView version' | tr '\r' ' ' || true)"
echo "WebView: $WEBVIEW"
if [ -z "$WEBVIEW" ]; then
  echo "::error::Android WebView provider not available."
  exit 1
fi

# Capture the accessibility tree where WebView exposes it; this is diagnostic,
# not a false pass criterion for text rendered inside Chromium.
adb shell uiautomator dump /sdcard/netfly-window.xml >/dev/null 2>&1 || true
adb pull /sdcard/netfly-window.xml "$OUT/window.xml" >/dev/null 2>&1 || true
if [ -f "$OUT/window.xml" ]; then
  grep -Eo 'class="[^"]*WebView[^"]*"' "$OUT/window.xml" | head -n 3 || true
fi

sleep 20
adb get-state
PID2="$(adb shell pidof ai.netfly.app 2>/dev/null | tr -d '\r' || true)"
if [ -z "$PID2" ]; then
  echo "::error::Netfly process did not survive the stability window."
  exit 1
fi
adb logcat -d -v time > "$OUT/logcat.txt"
if grep -E "FATAL EXCEPTION|Process: ai\.netfly\.app|Fatal signal.*ai\.netfly\.app|SIGSEGV.*netfly" "$OUT/logcat.txt" >/dev/null 2>&1; then
  echo "::error::Fatal Android crash detected."
  grep -E "FATAL EXCEPTION|Process: ai\.netfly\.app|Fatal signal.*ai\.netfly\.app|SIGSEGV.*netfly" "$OUT/logcat.txt" | tail -n 80
  exit 1
fi

# Capture app log when the debug package exposes run-as.
adb shell run-as ai.netfly.app sh -c 'find . -name app.log 2>/dev/null | head -1' > "$OUT/app-log-path.txt" 2>/dev/null || true
LOGPATH="$(tr -d '\r' < "$OUT/app-log-path.txt" | head -n 1)"
if [ -n "$LOGPATH" ]; then
  adb shell run-as ai.netfly.app cat "$LOGPATH" > "$OUT/app.log" 2>/dev/null || true
fi
[ -f "$OUT/app.log" ] || echo "app.log unavailable in this debug build" > "$OUT/app.log"

adb exec-out screencap -p > "$OUT/final-screen.png" || true
echo "ANDROID APK INSTALL + LAUNCH + STABILITY: PASS"
ls -la "$OUT"
