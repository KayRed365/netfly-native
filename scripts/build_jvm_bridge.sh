#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="${RUNNER_TEMP:-$ROOT/.tmp}/netfly-dex2jvm"
DEX2JVM_REPO="${DEX2JVM_REPO:-https://github.com/kksimp/dex2jvm.git}"
DEX2JVM_REF="${DEX2JVM_REF:-6041373e6403cf4f742fd3198b8328c1bcc53b9b}"

command -v java >/dev/null || { echo "JDK 21 is required" >&2; exit 1; }
command -v javac >/dev/null || { echo "javac is required" >&2; exit 1; }
command -v gradle >/dev/null || { echo "Gradle is required" >&2; exit 1; }

JAVA_MAJOR="$(java -version 2>&1 | sed -n '1s/.*version "\([0-9]*\).*/\1/p')"
if [[ -z "$JAVA_MAJOR" || "$JAVA_MAJOR" -lt 21 ]]; then
  echo "JDK 21+ is required, found: $(java -version 2>&1 | head -n1)" >&2
  exit 1
fi

rm -rf "$WORK"
git clone --filter=blob:none --no-checkout "$DEX2JVM_REPO" "$WORK"
git -C "$WORK" checkout --detach "$DEX2JVM_REF"
bash "$WORK/build.sh"

test -s "$WORK/build/dex2jvm.jar"
mkdir -p "$ROOT/jvm-bridge/libs" "$ROOT/src-tauri/resources"
cp "$WORK/build/dex2jvm.jar" "$ROOT/jvm-bridge/libs/dex2jvm.jar"

# JitPack can time out while resolving the immutable CloudStream library-jvm
# artifact. Do not fail the entire native build on a transient HEAD timeout:
# retry the Gradle resolution and print the resolved CloudStream artifact so the
# PR log proves whether we got the real JVM jar or an Android/plugin stub.
gradle_bridge() {
  gradle -p "$ROOT/jvm-bridge" --no-daemon --stacktrace clean jar printCloudstreamArtifacts
}

ok=0
for attempt in 1 2 3; do
  echo "=== JVM bridge Gradle build attempt $attempt/3 ==="
  if gradle_bridge; then
    ok=1
    break
  fi
  echo "!! Gradle bridge build failed on attempt $attempt"
  if [ "$attempt" -lt 3 ]; then
    sleep $((attempt * 20))
  fi
done
if [ "$ok" != "1" ]; then
  echo "JVM bridge Gradle build failed after 3 attempts" >&2
  exit 1
fi

BRIDGE_JAR="$ROOT/jvm-bridge/build/libs/jvm-bridge.jar"
test -s "$BRIDGE_JAR"
cp "$BRIDGE_JAR" "$ROOT/src-tauri/resources/jvm-bridge.jar"

# Smoke-test the exact jar that Tauri will bundle. A valid bridge must answer
# one JSON line with ok=true and dex2jvmAvailable=true.
RESPONSE="$(printf '%s\n' '{"id":"ci-health","action":"health"}' '{"action":"quit"}' | java -jar "$ROOT/src-tauri/resources/jvm-bridge.jar" | head -n1)"
echo "$RESPONSE"
python - "$RESPONSE" <<'PY'
import json, sys
payload = json.loads(sys.argv[1])
assert payload.get("ok") is True, payload
result = payload.get("result") or {}
assert result.get("dex2jvmAvailable") is True, payload
print("jvm-bridge smoke test: OK")
PY

sha256sum "$ROOT/src-tauri/resources/jvm-bridge.jar" || true
