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
# CloudStream `library` JVM jar, fetched with curl (Gradle's JitPack HEAD probe
# times out too often) and fed to Gradle as a local file.
# ---------------------------------------------------------------------------
CS_JAR="$ROOT/jvm-bridge/libs/cloudstream-library.jar"
CS_LIST="$ROOT/jvm-bridge/libs/cloudstream-library.list"
CS_BASE="https://jitpack.io/com/github/recloudstream/cloudstream/library-jvm"
CS_VERSIONS=(
  "${CLOUDSTREAM_LIBRARY_VERSION:-master-5024ace292-1}"
  "4.8.0"
  "master-SNAPSHOT"
)

# List a jar into a file. `jar tf` is the reference implementation and is
# always present next to javac; unzip is only a fallback. Never pipe a jar
# listing into `grep -q` under pipefail: grep closes the pipe early, the
# lister gets SIGPIPE (141) and the whole check fails even when the class
# is present.
list_jar() {
  local jar="$1" out="$2"
  if jar tf "$jar" > "$out" 2>/dev/null && [[ -s "$out" ]]; then
    return 0
  fi
  if command -v unzip >/dev/null 2>&1; then
    unzip -Z1 "$jar" > "$out" 2>/dev/null && [[ -s "$out" ]] && return 0
  fi
  return 1
}

fetch_cs_jar() {
  local version="$1"
  local url="$CS_BASE/$version/library-jvm-$version.jar"
  echo "--- fetching CloudStream library-jvm: $version"
  curl -fL --silent --show-error \
       --retry 6 --retry-all-errors --retry-delay 15 \
       --connect-timeout 30 --max-time 600 \
       -o "$CS_JAR.tmp" "$url" || return 1
  local size
  size="$(wc -c < "$CS_JAR.tmp" | tr -d ' ')"
  if [[ "$size" -lt 200000 ]]; then
    echo "!! $version returned only ${size} bytes, not a usable jar"
    rm -f "$CS_JAR.tmp"; return 1
  fi
  if ! list_jar "$CS_JAR.tmp" "$CS_LIST"; then
    echo "!! $version is not a readable zip/jar"
    rm -f "$CS_JAR.tmp"; return 1
  fi
  local classes
  classes="$(grep -c '\.class$' "$CS_LIST" || true)"
  if [[ "${classes:-0}" -lt 100 ]]; then
    echo "!! $version only has ${classes} .class entries, looks like a stub"
    rm -f "$CS_JAR.tmp"; return 1
  fi
  mv "$CS_JAR.tmp" "$CS_JAR"
  echo "CS-ARTIFACT library-jvm:$version -> $(basename "$CS_JAR") (${size} bytes, $(wc -l < "$CS_LIST" | tr -d ' ') entries, ${classes} classes)"
  return 0
}

CS_OK=0
for v in "${CS_VERSIONS[@]}"; do
  if fetch_cs_jar "$v"; then CS_OK=1; break; fi
done
if [[ "$CS_OK" != "1" ]]; then
  echo "!! could not download a usable CloudStream library-jvm jar from JitPack" >&2
  exit 1
fi

# ---------------------------------------------------------------------------
# Diagnostics only. The previous revision exited 1 here when an exact grep for
# MainAPI.class missed, which stopped the build before Gradle ever compiled and
# left no way to see what the jar really holds. javac is the authoritative
# check: if the API classes are absent, compilation fails and names the symbol.
# ---------------------------------------------------------------------------
echo "=== CS-JAR INVENTORY ==="
echo "--- top-level package prefixes:"
sed -n 's#^\([^/]*/[^/]*/[^/]*\)/.*#\1#p' "$CS_LIST" | sort -u | head -n 25 || true
echo "--- com/lagradost/cloudstream3 root classes (first 25):"
grep -E '^com/lagradost/cloudstream3/[^/]+\.class$' "$CS_LIST" | head -n 25 || true
echo "--- entries matching MainAPI or APIHolder (first 20):"
grep -E 'MainAPI|APIHolder' "$CS_LIST" | head -n 20 || true
echo "--- extractor classes: $(grep -c '/extractors/' "$CS_LIST" || true)"
echo "--- plugins package entries:"
grep -E '^com/lagradost/cloudstream3/plugins/' "$CS_LIST" | head -n 10 || true
echo "=== END CS-JAR INVENTORY ==="

gradle_bridge() {
  gradle -p "$ROOT/jvm-bridge" --no-daemon --stacktrace clean jar
}

ok=0
for attempt in 1 2 3; do
  echo "=== JVM bridge Gradle build attempt $attempt/3 ==="
  if gradle_bridge; then ok=1; break; fi
  echo "!! Gradle bridge build failed on attempt $attempt"
  if [ "$attempt" -lt 3 ]; then sleep $((attempt * 20)); fi
done
if [ "$ok" != "1" ]; then
  echo "JVM bridge Gradle build failed after 3 attempts" >&2
  exit 1
fi

BRIDGE_JAR="$ROOT/jvm-bridge/build/libs/jvm-bridge.jar"
test -s "$BRIDGE_JAR"
cp "$BRIDGE_JAR" "$ROOT/src-tauri/resources/jvm-bridge.jar"
echo "bridge jar: $(wc -c < "$ROOT/src-tauri/resources/jvm-bridge.jar" | tr -d ' ') bytes"
