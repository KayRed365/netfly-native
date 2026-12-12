#!/usr/bin/env bash
# E2E APK sur l'émulateur : Appium 2.x + UiAutomator2 + spec WebdriverIO.
# android-emulator-runner exécute le champ `script` ligne par ligne via sh -c :
# tout le flux (blocs for/if compris) vit donc ici, le workflow n'appelle que
# `bash e2e/android/run_e2e.sh`.
set -o pipefail
rm -rf out e2e/android/out
mkdir -p e2e/android/out out
echo "== device =="; adb devices -l

# Appium 2.x : les drivers 10.x exigent le serveur ^4 ; 4.2.9 est la dernière
# version compatible avec un serveur 2.x (^2.4.1 || ^3.0.0-beta.0).
npm install --no-save --no-audit --no-fund appium@2 webdriverio
npx appium driver install --source npm appium-uiautomator2-driver@4.2.9
npx appium driver list --installed
npx appium --relaxed-security > out/appium.log 2>&1 &
APPIUM_PID=$!
for i in $(seq 1 60); do
  curl -s -o /dev/null http://127.0.0.1:4723/status && break
  sleep 2
done
curl -s http://127.0.0.1:4723/status || { echo "::error::appium injoignable"; cat out/appium.log; exit 1; }

node e2e/android/spec.mjs
RESULT=$?

# L'application doit toujours être vivante.
if ! adb shell pidof ai.netfly.app; then
  echo "::error::le process Netfly a disparu (crash)"
  RESULT=1
fi

# Crash natif ? (Rust/Panics/AndroidRuntime)
adb logcat -d -v time > out/logcat.txt
if grep -E "FATAL EXCEPTION|Force finishing activity ai.netfly.app|ai\.netfly\.app.*AndroidRuntime" out/logcat.txt; then
  echo "::error::crash détecté dans logcat"
  RESULT=1
fi

# CHANTIER 1 : app.log depuis l'appareil (build debug -> run-as).
adb shell run-as ai.netfly.app sh -c 'find . -name "app.log" 2>/dev/null' | head -3 | while read -r f; do
  [ -n "$f" ] && adb shell run-as ai.netfly.app cat "${f#./}" > "out/$(basename "$f")" || true
done
[ -f out/app.log ] || echo "app.log introuvable via run-as" | tee out/app.log.absent

adb exec-out screencap -p > out/final-screen.png || true
cp e2e/android/out/*.png out/ 2>/dev/null || true
kill $APPIUM_PID 2>/dev/null || true
ls -la out
exit $RESULT
