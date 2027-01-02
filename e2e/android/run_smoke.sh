#!/usr/bin/env bash
# Deterministic Android emulator smoke: install, launch and verify app survival + rendered UI.
# Every adb operation is bounded so a lost emulator fails fast with diagnostics.
set -euo pipefail
TAG="${1:-a1}"
OUT="out/$TAG"
APK="${NETFLY_APK:-netfly-e2e.apk}"
rm -rf "$OUT"
mkdir -p "$OUT"

# Stream logcat from before launch; a post-crash "logcat -d" can be empty
# when adb disconnects at the same time as the process.
adb logcat -c >/dev/null 2>&1 || true
adb logcat -v time > "$OUT/logcat.txt" 2>&1 &
LOGCAT_PID=$!
stop_logcat() {
  if [ -n "${LOGCAT_PID:-}" ]; then
    kill "$LOGCAT_PID" 2>/dev/null || true
    wait "$LOGCAT_PID" 2>/dev/null || true
    LOGCAT_PID=""
  fi
}
trap stop_logcat EXIT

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
  stop_logcat
  grep -E "FATAL EXCEPTION|Process: ai\.netfly\.app|Fatal signal|SIGSEGV|am_crash|am_anr" "$OUT/logcat.txt" | tail -n 100 || true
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

# Real ExoPlayer decode smoke on the Android emulator. This is intentionally
# separate from the WebView UI smoke: it must render a video frame and advance
# the playback clock, not merely keep the app process alive.
echo "== ExoPlayer HTTP media decode smoke =="
command -v ffmpeg >/dev/null 2>&1 || { sudo apt-get update -qq && sudo apt-get install -y ffmpeg; }
MEDIA_DIR="$(mktemp -d)"
ffmpeg -hide_banner -loglevel error -f lavfi -i "testsrc=size=640x360:rate=24" -f lavfi -i "sine=frequency=880:sample_rate=44100" -t 12 -c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac -movflags +faststart "$MEDIA_DIR/netfly-e2e.mp4"
python3 -m http.server 8765 --bind 0.0.0.0 --directory "$MEDIA_DIR" > "$OUT/media-http.log" 2>&1 &
MEDIA_SERVER_PID=$!
cleanup_media_server() {
  if [ -n "${MEDIA_SERVER_PID:-}" ]; then kill "$MEDIA_SERVER_PID" 2>/dev/null || true; wait "$MEDIA_SERVER_PID" 2>/dev/null || true; fi
  rm -rf "$MEDIA_DIR"
}
trap 'cleanup_media_server; stop_logcat' EXIT
for attempt in 1 2 3 4 5; do
  if curl -fsS http://127.0.0.1:8765/netfly-e2e.mp4 -o /dev/null; then break; fi
  sleep 1
done
adb_timeout 20 shell am start -n ai.netfly.app/ai.netfly.player.PlayerActivity --es url "http://10.0.2.2:8765/netfly-e2e.mp4" --es title "Netfly ExoPlayer E2E"
sleep 9
MEDIA_LOG="$(adb_timeout 30 logcat -d -s NetflyPlayer:I NetflyPlayer:E 2>/dev/null || true)"
printf '%s\n' "$MEDIA_LOG" | grep -E '\[torrent\] (first_frame|progress_check|exoplayer_error|first_frame_timeout)' | tail -n 20 || true
python3 - "$MEDIA_LOG" <<'PY'
import re, sys
log = sys.argv[1]
frame = re.search(r'\[torrent\] first_frame .*dimensions=(\d+)x(\d+)', log)
progress = re.search(r'\[torrent\] progress_check .*deltaMs=(-?\d+)', log)
if not frame:
    raise SystemExit("::error::ExoPlayer never rendered a first video frame")
width, height = map(int, frame.groups())
if width <= 0 or height <= 0:
    raise SystemExit(f"::error::Invalid rendered video dimensions: {width}x{height}")
if not progress:
    raise SystemExit("::error::ExoPlayer did not emit the 3-second progress check")
delta = int(progress.group(1))
if delta < 2000:
    raise SystemExit(f"::error::Video clock did not advance sufficiently: deltaMs={delta}")
print(f"EXOPLAYER MEDIA PASS (emulator): frame={width}x{height}; position delta={delta}ms")
PY
python3 -m pip install --quiet Pillow
adb_timeout 20 exec-out screencap -p > "$OUT/player-screen.png"
python3 - "$OUT/player-screen.png" <<'PY'
import sys
from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB")
pixels = list(im.getdata())
visible = sum(1 for r,g,b in pixels if max(r,g,b) >= 40)
ratio = visible / max(1, len(pixels))
print(f"Player screenshot {im.width}x{im.height}: visible pixels {ratio:.2%}")
if ratio < 0.05:
    raise SystemExit("::error::Player screenshot is effectively black")
PY
cleanup_media_server
MEDIA_SERVER_PID=""

stop_logcat
if grep -E "FATAL EXCEPTION|Process: ai\.netfly\.app|Fatal signal.*ai\.netfly\.app|SIGSEGV.*netfly|am_crash|am_anr" "$OUT/logcat.txt" >/dev/null 2>&1; then
  echo "::error::Fatal Android crash detected."
  grep -E "FATAL EXCEPTION|Process: ai\.netfly\.app|Fatal signal.*ai\.netfly\.app|SIGSEGV.*netfly" "$OUT/logcat.txt" | tail -n 80
  exit 1
fi

# A live Android process is not proof that the remote PWA rendered. Reject
# JavaScript parse/runtime startup failures before accepting the screenshot.
if grep -E 'Tauri/Console.*(Uncaught SyntaxError|Uncaught ReferenceError|Failed to load module script)' "$OUT/logcat.txt" >/dev/null 2>&1; then
  echo "::error::PWA JavaScript failed during WebView startup; UI is not validated."
  grep -E 'Tauri/Console.*(Uncaught SyntaxError|Uncaught ReferenceError|Failed to load module script)' "$OUT/logcat.txt" | tail -n 30
  exit 1
fi

timeout --kill-after=5s 20s adb exec-out screencap -p > "$OUT/final-screen.png" 2>/dev/null || true
test -s "$OUT/final-screen.png" || { echo "::error::Android screenshot missing or empty."; exit 1; }
python3 -m pip install --quiet Pillow
python3 - "$OUT/final-screen.png" <<'PY'
import sys
from PIL import Image

image = Image.open(sys.argv[1]).convert("RGB")
pixels = list(image.getdata())
if not pixels:
    raise SystemExit("::error::Screenshot contains no pixels.")
visible = sum(1 for r, g, b in pixels if max(r, g, b) >= 40)
ratio = visible / len(pixels)
print(f"Screenshot: {image.width}x{image.height}; non-black UI pixels: {ratio:.2%} (minimum 1%)")
if ratio < 0.01:
    raise SystemExit("::error::Screenshot is effectively blank/black; UI render not validated.")
PY

echo "ANDROID APK INSTALL + LAUNCH + STABILITY + UI RENDER: PASS"
ls -la "$OUT"
