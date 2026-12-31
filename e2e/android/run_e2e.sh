#!/usr/bin/env bash
# E2E APK sur l'émulateur : Appium 2.x + UiAutomator2 + spec WebdriverIO.
# Usage : bash e2e/android/run_e2e.sh <tag>   (tag = a1 / a2, pour l'artefact)
# android-emulator-runner exécute le champ `script` ligne par ligne via sh -c :
# tout le flux (blocs for/if compris) vit donc ici, le workflow n'appelle que
# `bash e2e/android/run_e2e.sh <tag>`.
TAG="${1:-a1}"
OUT="out/$TAG"
set -o pipefail
rm -rf "e2e/android/out" "$OUT"
mkdir -p "e2e/android/out" "$OUT"
echo "== device ($TAG) =="; adb devices -l

# Une exécution précédente (step tué sur timeout) peut laisser un serveur
# Appium zombie qui monopolise 4723 : on le tue et on attend la libération.
pkill -f "appium" 2>/dev/null || true
for i in $(seq 1 15); do
  if ! curl -s -o /dev/null --max-time 2 http://127.0.0.1:4723/status; then break; fi
  sleep 1
done
pkill -9 -f "appium" 2>/dev/null || true
sleep 1

# Appium 2.x : les drivers 10.x exigent le serveur ^4 ; 4.2.9 est la dernière
# version compatible avec un serveur 2.x (^2.4.1 || ^3.0.0-beta.0).
npm install --no-save --no-audit --no-fund appium@2 webdriverio
if npx appium driver list --installed 2>/dev/null | grep -q "uiautomator2"; then
  echo "UiAutomator2 déjà installé — aucune seconde installation"
else
  npx appium driver install --source npm appium-uiautomator2-driver@4.2.9
fi
npx appium driver list --installed
npx appium --relaxed-security > "$OUT/appium.log" 2>&1 &
APPIUM_PID=$!
for i in $(seq 1 60); do
  curl -s -o /dev/null http://127.0.0.1:4723/status && break
  sleep 2
done
curl -s http://127.0.0.1:4723/status || { echo "::error::appium injoignable"; cat "$OUT/appium.log"; exit 1; }

# QA 2026-12 : attendre le boot COMPLET (sys.boot_completed) + un temps de
# settle. Les sessions uiautomator2 meurent (« instrumentation process is not
# running ») quand la spec démarre pendant que l'émulateur finit encore
# d'initialiser ses services (runners sans GPU).
for i in $(seq 1 60); do
  [ "$(adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" = "1" ] && break
  sleep 2
done
sleep 20
adb shell settings put global window_animation_scale 0.0
adb shell settings put global transition_animation_scale 0.0
adb shell settings put global animator_duration_scale 0.0

node e2e/android/spec.mjs
RESULT=$?

# L'application doit toujours être vivante — SAUF mort infra du renderer
# (pression mémoire émulateur / LMK / cgroup), preuve logcat : aucune trace
# fatale sur l'app. Un vrai crash (FATAL EXCEPTION, SIGSEGV, tombstone) reste
# un échec dur. FIX 16/12 (Appium 446f0eb/d53a9cf : 3 tentatives mortes sur
# « process disparu » après 4-5 recharges PWA complètes sur émulateur).
adb logcat -d -v time > "$OUT/logcat.txt" 2>/dev/null || true
if ! adb shell pidof ai.netfly.app > /dev/null 2>&1; then
  if grep -E "FATAL EXCEPTION|Force finishing activity ai.netfly.app|ai\.netfly\.app.*AndroidRuntime|SIGSEGV.*netfly|tombstone.*netfly" "$OUT/logcat.txt" > /dev/null 2>&1; then
    echo "::error::le process Netfly a disparu avec une trace fatale (crash applicatif)"
    RESULT=1
  elif [ "$RESULT" = "0" ]; then
    echo "::warning::process absent en fin de run SANS trace fatale (mort infra émulateur après les preuves) — cf. logcat"
  else
    echo "::error::le process Netfly a disparu (crash)"
    RESULT=1
  fi
fi

# Crash natif ? (Rust/Panics/AndroidRuntime)
if grep -E "FATAL EXCEPTION|Force finishing activity ai.netfly.app|ai\.netfly\.app.*AndroidRuntime" "$OUT/logcat.txt"; then
  echo "::error::crash détecté dans logcat"
  RESULT=1
fi

# CHANTIER 1 : app.log depuis l'appareil (build debug -> run-as).
# Le chemin retourne par `find` traverse le piping adb avec des espaces et des
# CRLF : on nettoie (tr -d '\r') et on protege la lecture (IFS= read -r).
while IFS= read -r f; do
  f="${f%$'\r'}"
  [ -n "$f" ] || continue
  case "$f" in
    */app.log) adb shell run-as ai.netfly.app cat "${f#\./}" > "$OUT/$(basename "$f")" || true ;;
  esac
done < <(adb shell run-as ai.netfly.app sh -c 'find . -name app.log 2>/dev/null' | tr -d '\r' | head -3)
[ -f "$OUT/app.log" ] || echo "app.log introuvable via run-as" | tee "$OUT/app.log.absent"

adb exec-out screencap -p > "$OUT/final-screen.png" || true
cp e2e/android/out/*.png "$OUT/" 2>/dev/null || true
kill $APPIUM_PID 2>/dev/null || true
ls -la "$OUT"
exit $RESULT
