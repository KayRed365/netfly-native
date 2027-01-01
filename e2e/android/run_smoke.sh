#!/usr/bin/env bash
# Deterministic Android emulator smoke: install, launch and verify app survival.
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

stop_logcat
if grep -E "FATAL EXCEPTION|Process: ai\.netfly\.app|Fatal signal.*ai\.netfly\.app|SIGSEGV.*netfly|am_crash|am_anr" "$OUT/logcat.txt" >/dev/null 2>&1; then
  echo "::error::Fatal Android crash detected."
  grep -E "FATAL EXCEPTION|Process: ai\.netfly\.app|Fatal signal.*ai\.netfly\.app|SIGSEGV.*netfly" "$OUT/logcat.txt" | tail -n 80
  exit 1
fi

# Android 9/emulator: shell screencap + adb pull is more reliable than exec-out
# for binary PNG streams on some adb/emulator combinations.
adb_timeout 20 shell screencap -p /sdcard/netfly-e2e-screen.png >/dev/null 2>&1 || true
timeout --kill-after=5s 20s adb pull /sdcard/netfly-e2e-screen.png "$OUT/final-screen.png" >/dev/null 2>&1 || true
adb_timeout 10 shell rm -f /sdcard/netfly-e2e-screen.png >/dev/null 2>&1 || true

# Une capture présente mais noire ne constitue PAS une preuve d'interface.
# Décode le PNG avec la bibliothèque standard et vérifie une vraie variation
# de pixels (supporte les captures Android RGBA/RGB en 8 bits).
python3 - "$OUT/final-screen.png" <<'PY'
import struct, sys, zlib
path = sys.argv[1]
raw = open(path, "rb").read()
assert raw[:8] == b"\x89PNG\r\n\x1a\n", "capture absente ou PNG invalide"
pos, chunks = 8, []
while pos < len(raw):
    n = struct.unpack(">I", raw[pos:pos+4])[0]
    kind = raw[pos+4:pos+8]
    data = raw[pos+8:pos+8+n]
    pos += 12 + n
    if kind == b"IHDR":
        width, height, depth, color, comp, filt, interlace = struct.unpack(">IIBBBBB", data)
    elif kind == b"IDAT":
        chunks.append(data)
    elif kind == b"IEND":
        break
assert width >= 200 and height >= 300, f"capture trop petite: {width}x{height}"
assert depth == 8 and color in (2, 6) and interlace == 0, f"format PNG non pris en charge: depth={depth}, color={color}, interlace={interlace}"
bpp = 3 if color == 2 else 4
stride = width * bpp
data = zlib.decompress(b"".join(chunks))
prev = bytearray(stride)
samples = set()
offset = 0
for y in range(height):
    mode = data[offset]; offset += 1
    row = bytearray(data[offset:offset+stride]); offset += stride
    for i in range(stride):
        a = row[i-bpp] if i >= bpp else 0
        b = prev[i]
        c = prev[i-bpp] if i >= bpp else 0
        if mode == 1: row[i] = (row[i] + a) & 255
        elif mode == 2: row[i] = (row[i] + b) & 255
        elif mode == 3: row[i] = (row[i] + ((a+b)//2)) & 255
        elif mode == 4:
            p = a+b-c
            pa, pb, pc = abs(p-a), abs(p-b), abs(p-c)
            pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
            row[i] = (row[i] + pr) & 255
        elif mode != 0: raise AssertionError(f"filtre PNG inconnu: {mode}")
    if y % max(1, height//40) == 0:
        for x in range(0, width, max(1, width//40)):
            i = x*bpp
            samples.add(tuple(row[i:i+3]))
    prev = row
assert len(samples) >= 12, f"écran probablement noir/vide: seulement {len(samples)} couleurs échantillonnées"
print(f"UI pixels: PASS ({width}x{height}, {len(samples)} couleurs échantillonnées)")
PY

# Ne traiter comme fatales que les erreurs issues des assets applicatifs.
# Android System WebView 66 émet aussi quelques SyntaxError sur des scripts
# injectés par Tauri à la racine (File: http://tauri.localhost/), mais l'app
# continue et son bundle /assets/ s'exécute. Ces messages sont diagnostiques,
# pas une preuve d'échec du bundle PWA.
APP_JS_ERRORS="$(grep -Ei 'Uncaught SyntaxError|Uncaught ReferenceError' "$OUT/logcat.txt" | grep -E 'File: .*\/assets\/' || true)"
if [ -n "$APP_JS_ERRORS" ]; then
  echo "::error::Erreur JavaScript non interceptée dans un asset applicatif."
  printf '%s\n' "$APP_JS_ERRORS" | tail -n 30
  exit 1
fi
if grep -F 'globalThis is not defined' "$OUT/logcat.txt" >/dev/null 2>&1; then
  echo "::error::Polyfill globalThis absent dans Android WebView."
  exit 1
fi
if ! grep -E 'File: .*\/assets\/index-[^ ]+\.js.*\[netfly-native\]' "$OUT/logcat.txt" >/dev/null 2>&1; then
  echo "::error::Le bundle PWA n'a pas exécuté le bootstrap Netfly attendu."
  exit 1
fi

echo "ANDROID APK INSTALL + LAUNCH + STABILITY + NON-BLANK UI: PASS"
ls -la "$OUT"
