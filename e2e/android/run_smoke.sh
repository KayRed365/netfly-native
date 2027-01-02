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
  if [ -n "${FIXTURE_PID:-}" ]; then
    kill "$FIXTURE_PID" 2>/dev/null || true
    wait "$FIXTURE_PID" 2>/dev/null || true
    FIXTURE_PID=""
  fi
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

if [ -n "${NETFLY_PLAYER_TEST_APK:-}" ]; then
  echo "== Native ExoPlayer instrumentation E2E =="
  test -s "$NETFLY_PLAYER_TEST_APK" || { echo "::error::Player instrumentation APK missing"; exit 1; }
  test -s "${NETFLY_E2E_FIXTURE:-}" || { echo "::error::Android playback fixture missing"; exit 1; }
  if [ -n "${NETFLY_TORRENT_STREAM_URL:-}" ]; then
    STREAM_URL="$NETFLY_TORRENT_STREAM_URL"
    STREAM_PORT="$(python3 -c 'import sys,urllib.parse; print(urllib.parse.urlparse(sys.argv[1]).port)' "$STREAM_URL")"
    test -n "$STREAM_PORT" || { echo "::error::Torrent Range URL has no port"; exit 1; }
    adb_timeout 20 reverse "tcp:$STREAM_PORT" "tcp:$STREAM_PORT"
    echo "[ANDROID_TORRENT_E2E] using real librqbit Range URL: $STREAM_URL"
  else
    python3 scripts/e2e_range_server.py --file "$NETFLY_E2E_FIXTURE" --host 127.0.0.1 --port 18765 > "$OUT/range-fixture-server.log" 2>&1 &
    FIXTURE_PID=$!
    sleep 1
    if ! kill -0 "$FIXTURE_PID" 2>/dev/null; then
      cat "$OUT/range-fixture-server.log"
      echo "::error::Range fixture server failed to start"
      exit 1
    fi
    adb_timeout 20 reverse tcp:18765 tcp:18765
    STREAM_URL="http://127.0.0.1:18765/fixture.mp4"
  fi
  adb_timeout 60 install -r "$NETFLY_PLAYER_TEST_APK"
  set +e
  adb_timeout 120 shell am instrument -w -e netfly.fixtureUrl "$STREAM_URL" ai.netfly.player.test/androidx.test.runner.AndroidJUnitRunner > "$OUT/player-instrumentation.txt" 2>&1
  INSTRUMENTATION_STATUS=$?
  set -e
  cat "$OUT/player-instrumentation.txt"
  if [ "$INSTRUMENTATION_STATUS" -ne 0 ] || ! grep -q "OK (1 test)" "$OUT/player-instrumentation.txt"; then
    echo "::error::Native ExoPlayer instrumentation did not pass"
    cat "$OUT/range-fixture-server.log"
    exit 1
  fi
  grep -q "\[ANDROID_PLAYBACK_E2E\] first_frame=true" "$OUT/player-instrumentation.txt" || {
    echo "::error::No first-frame/progress/seek evidence in instrumentation output"
    exit 1
  }
  if [ -n "${NETFLY_TORRENT_ENGINE_LOG:-}" ]; then
    sleep 2
    if ! grep -Eq '\\[ANDROID_TORRENT_FIXTURE\\] received_bytes=[1-9][0-9]*' "$NETFLY_TORRENT_ENGINE_LOG"; then
      echo "::error::ExoPlayer did not cause the real librqbit leecher to receive torrent bytes"
      cat "$NETFLY_TORRENT_ENGINE_LOG"
      exit 1
    fi
    grep '\\[ANDROID_TORRENT_FIXTURE\\] received_bytes=' "$NETFLY_TORRENT_ENGINE_LOG" | tail -n 5
  fi
  if [ -n "${FIXTURE_PID:-}" ]; then kill "$FIXTURE_PID" 2>/dev/null || true; fi
  echo "ANDROID NATIVE EXOPLAYER RENDER + PROGRESS + SEEK: PASS"
fi

echo "ANDROID APK INSTALL + LAUNCH + STABILITY + UI RENDER: PASS"
ls -la "$OUT"
