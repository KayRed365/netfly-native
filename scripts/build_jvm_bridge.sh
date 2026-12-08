#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="${RUNNER_TEMP:-$ROOT/.tmp}/netfly-dex2jvm"
DEX2JVM_REPO="${DEX2JVM_REPO:-https://github.com/kksimp/dex2jvm.git}"
DEX2JVM_REF="${DEX2JVM_REF:-6041373e6403cf4f742fd3198b8328c1bcc53b9b}"

command -v java >/dev/null || { echo "JDK 21 is required" >&2; exit 1; }
command -v javac >/dev/null || { echo "javac is required" >&2; exit 1; }
command -v gradle >/dev/null || { echo "Gradle is required" >&2; exit 1; }
command -v curl >/dev/null || { echo "curl is required" >&2; exit 1; }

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

# ---------------------------------------------------------------------------
# CloudStream `library` JVM jar.
#
# Letting Gradle resolve this from JitPack is unreliable: JitPack regularly
# stalls on the HEAD probe and Gradle fails the whole build with
# "Could not HEAD ... Read timed out". curl, with explicit retries and a long
# timeout, gets through where Gradle's resolver gives up, so fetch the jar
# here and feed it to Gradle as a local file.
# ---------------------------------------------------------------------------
CS_JAR="$ROOT/jvm-bridge/libs/cloudstream-library.jar"
CS_BASE="https://jitpack.io/com/github/recloudstream/cloudstream/library-jvm"
# Candidate builds, newest known-good first. JitPack keeps immutable builds
# around, so the first one that answers wins.
CS_VERSIONS=(
  "${CLOUDSTREAM_LIBRARY_VERSION:-master-5024ace292-1}"
  "master-SNAPSHOT"
  "pre-release"
)

fetch_cs_jar() {
  local version="$1"
  local url="$CS_BASE/$version/library-jvm-$version.jar"
  echo "--- fetching CloudStream library-jvm: $version"
  # First call warms JitPack (it may build on demand and answer 4xx meanwhile).
  curl -fL --silent --show-error \
       --retry 6 --retry-all-errors --retry-delay 15 \
       --connect-timeout 30 --max-time 600 \
       -o "$CS_JAR.tmp" "$url" || return 1
  # A real library jar is several MB; anything tiny is an error page or stub.
  local size
  size="$(wc -c < "$CS_JAR.tmp" | tr -d ' ')"
  if [[ "$size" -lt 200000 ]]; then
    echo "!! $version returned only ${size} bytes, not a usable jar"
    rm -f "$CS_JAR.tmp"
    return 1
  fi
  if ! unzip -l "$CS_JAR.tmp" >/dev/null 2>&1; then
    echo "!! $version is not a valid zip/jar"
    rm -f "$CS_JAR.tmp"
    return 1
  fi
  mv "$CS_JAR.tmp" "$CS_JAR"
  echo "CS-ARTIFACT library-jvm:$version -> $(basename "$CS_JAR") (${size} bytes)"
  return 0
}

CS_OK=0
for v in "${CS_VERSIONS[@]}"; do
  if fetch_cs_jar "$v"; then CS_OK=1; break; fi
done

if [[ "$CS_OK" != "1" ]]; then
  echo "!! could not download the CloudStream library-jvm jar from JitPack" >&2
  exit 1
fi

# Prove the jar really carries the extension API surface, not an Android stub.
echo "--- CloudStream jar sanity check"
for CLASS in \
  "com/lagradost/cloudstream3/MainAPI.class" \
  "com/lagradost/cloudstream3/MainAPIKt.class" \
  "com/lagradost/cloudstream3/APIHolder.class"
do
  if unzip -l "$CS_JAR" | grep -q "$CLASS"; then
    echo "  ok  $CLASS"
  else
    echo "  !!  missing $CLASS" >&2
    exit 1
  fi
done
echo "CS-EXTRACTORS: $(unzip -l "$CS_JAR" | grep -c 'extractors/' || true) extractor classes"

gradle_bridge() {
  gradle -p "$ROOT/jvm-bridge" --no-daemon --stacktrace clean jar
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
echo "bridge jar: $(wc -c < "$ROOT/src-tauri/resources/jvm-bridge.jar" | tr -d ' ') bytes"
