#!/usr/bin/env bash
# Scripts that downloads real public CloudStream French plugins and runs the
# JVM bridge "inspect" action on each. The diagnostic tells us exactly which
# Android or CloudStream class is missing from the mocks so we can add it.
# This script is intentionally non-fatal: its exit code is always 0.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
JAR="$ROOT/src-tauri/resources/jvm-bridge.jar"
WORK="${RUNNER_TEMP:-/tmp}/cs3-inspect"
mkdir -p "$WORK"

if ! test -s "$JAR"; then
  echo "jvm-bridge.jar not built yet — run build_jvm_bridge.sh first"
  exit 0
fi

command -v java >/dev/null || { echo "java not found"; exit 0; }

# ------------------------------------------------------------------
# Real public French CloudStream plugins
# ------------------------------------------------------------------
declare -A PLUGINS
# Movix: films/séries/anime, 45+ extracteurs, maintenu actif 2026-06
PLUGINS["MovixCloudstream"]="https://github.com/blizzx4644/Movix-cloudstream/raw/refs/heads/main/MovixCloudstream.cs3"
# WiflixProvider: Wiflix/Flemmix VF/VOSTFR, maintenu actif 2026
PLUGINS["WiflixProvider"]="https://raw.githubusercontent.com/mouradchaouche/cloudstream-frenchrepo/main/Build/WiflixProvider.cs3"
# FsMirrorLol: French-Stream miroir, maintenu actif 2026
PLUGINS["FsMirrorLol"]="https://raw.githubusercontent.com/mouradchaouche/cloudstream-frenchrepo/main/Build/FsMirrorLol.cs3"

TOTAL_OK=0
TOTAL=0

for NAME in "${!PLUGINS[@]}"; do
  URL="${PLUGINS[$NAME]}"
  DEST="$WORK/${NAME}.cs3"
  TOTAL=$((TOTAL + 1))

  echo "======================================================"
  echo "Plugin : $NAME"
  echo "URL    : $URL"
  echo "------------------------------------------------------"

  if ! curl -fsSL --max-time 20 -o "$DEST" "$URL"; then
    echo "DOWNLOAD FAILED — skipping"
    continue
  fi

  SIZE=$(wc -c < "$DEST" 2>/dev/null || echo 0)
  echo "Downloaded: ${SIZE} bytes"

  RESPONSE=$(printf '%s\n' \
    "{\"id\":\"inspect-${NAME}\",\"action\":\"inspect\",\"pluginPath\":\"${DEST}\"}" \
    '{"action":"quit"}' \
    | java -jar "$JAR" 2>/dev/null | head -n1)

  echo "Response: $RESPONSE"

  python3 - "$RESPONSE" "$NAME" <<'PY'
import json, sys
raw, name = sys.argv[1], sys.argv[2]
try:
    p = json.loads(raw)
except Exception as e:
    print(f"  PARSE ERROR: {e}")
    sys.exit(0)

r = p.get("result") or {}
stage = r.get("stage", "?")
print(f"  stage        : {stage}")
print(f"  dex files    : {r.get('dexFiles', '?')}")
print(f"  pluginClass  : {r.get('pluginClassName', '?')}")
loaded = r.get('loaded')
if loaded:
    print(f"  loaded class : {loaded}")
    print(f"  superclass   : {r.get('superclass', '?')}")
    print(f"  declaredMeth : {r.get('declaredMethods', '?')}")
missing = r.get("missingClass")
if missing:
    print(f"  MISSING CLASS: {missing}  <-- add this mock")
err = r.get("error") or (p.get("error") or {}).get("message")
if err:
    print(f"  error        : {err}")
causes = r.get("causes", [])
for c in causes:
    print(f"  caused by    : {c}")
if stage == "linked" and p.get("ok"):
    print(f"  >>> {name}: OK — plugin links and loads cleanly")
else:
    print(f"  >>> {name}: NOT YET — see stage/error above")
PY

  # count ok
  if echo "$RESPONSE" | python3 -c "import json,sys; p=json.load(sys.stdin); r=p.get('result',{}); sys.exit(0 if r.get('stage')=='linked' and p.get('ok') else 1)" 2>/dev/null; then
    TOTAL_OK=$((TOTAL_OK + 1))
  fi
done

echo "======================================================"
echo "SUMMARY: $TOTAL_OK / $TOTAL plugins reached stage=linked"
echo "======================================================"
exit 0
