#!/usr/bin/env bash
# Deterministic Android emulator smoke: install, launch and verify app survival.
# Every adb operation is bounded so a lost emulator fails fast with diagnostics.
set -euo pipefail
TAG="${1:-a1}"
OUT="out/$TAG"
APK="${NETFLY_APK:-netfly-e2e.apk}"
rm -rf "$OUT"
mkdir -p "$OUT"

adb_timeout() {
  local seconds="$1"; shift
  timeout --kill-after=5s "${seconds}s" adb "$@"
}

echo "== Android device =="
adb_timeout 20 devices -l
adb_timeout 20 wait-for-device
STATE="$(adb_timeout 20 get-state | tr -d '\r')"
test "$STATE" = "device" || { echo "::error::ADB device state is $STATE"; exit 1; }

test -s "$APK" || { echo "::error::APK missing: $APK"; exit 1; }
echo "== Install APK =="
adb_timeout 180 install -r "$APK"

echo "== Launch Netfly =="
adb_timeout 20 shell am force-stop ai.netfly.app || true
adb_timeout 30 shell monkey -p ai.netfly.app 1
sleep 20

echo "== Verify process and activity =="
STATE="$(adb_timeout 20 get-state | tr -d '\r')"
test "$STATE" = "device" || { echo "::error::Emulator disconnected after launch"; exit 1; }
PID="$(adb_timeout 20 shell pidof ai.netfly.app 2>/dev/null | tr -d '\r' || true)"
if [ -z "$PID" ]; then
  timeout --kill-after=5s 20s adb logcat -d -v time > "$OUT/logcat.txt" 2>&1 || true
  grep -E "FATAL EXCEPTION|Process: ai\.netfly\.app|Fatal signal|SIGSEGV" "$OUT/logcat.txt" | tail -n 60 || true
  echo "::error::Netfly process exited after launch."
  exit 1
fi
echo "Netfly process alive: $PID"

ACTIVITY="$(adb_timeout 30 shell dumpsys activity activities | grep -E 'mResumedActivity|topResumedActivity' | grep 'ai.netfly.app' | tail -n 1 || true)"
if [ -z "$ACTIVITY" ]; then
  echo "::error::Netfly is not the resumed Android activity."
  exit 1
fi
echo "Resumed activity: $ACTIVITY"

WEBVIEW="$(adb_timeout 30 shell dumpsys webviewupdate 2>/dev/null | grep -E 'Current WebView package|Current WebView version' | tr '\r' ' ' || true)"
echo "WebView: $WEBVIEW"
if [ -z "$WEBVIEW" ]; then
  echo "::error::Android WebView provider not available."
  exit 1
fi

echo "== Stability window =="
sleep 15
STATE="$(adb_timeout 20 get-state | tr -d '\r')"
test "$STATE" = "device" || { echo "::error::Emulator disconnected during stability window"; exit 1; }
PID2="$(adb_timeout 20 shell pidof ai.netfly.app 2>/dev/null | tr -d '\r' || true)"
if [ -z "$PID2" ]; then
  echo "::error::Netfly process did not survive the stability window."
  exit 1
fi

timeout --kill-after=5s 20s adb logcat -d -v time > "$OUT/logcat.txt" 2>&1 || true
if grep -E "FATAL EXCEPTION|Process: ai\.netfly\.app|Fatal signal.*ai\.netfly\.app|SIGSEGV.*netfly" "$OUT/logcat.txt" >/dev/null 2>&1; then
  echo "::error::Fatal Android crash detected."
  grep -E "FATAL EXCEPTION|Process: ai\.netfly\.app|Fatal signal.*ai\.netfly\.app|SIGSEGV.*netfly" "$OUT/logcat.txt" | tail -n 80
  exit 1
fi

timeout --kill-after=5s 20s adb exec-out screencap -p > "$OUT/final-screen.png" 2>/dev/null || true
echo "ANDROID APK INSTALL + LAUNCH + STABILITY: PASS"
ls -la "$OUT"
