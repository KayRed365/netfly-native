#!/usr/bin/env bash
# Runs a real CloudStream plugin end to end: load() then search("Vikings").
# Unlike inspect_cs3.sh (which only proves the class links), this proves the
# plugin actually executes and returns titles.
#
# Non-fatal on purpose: its job is to print the next missing class, not to
# break the build while the mocks are still being completed.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
JAR="$ROOT/src-tauri/resources/jvm-bridge.jar"
WORK="${RUNNER_TEMP:-/tmp}/cs3-search"
QUERY="${1:-Vikings}"
mkdir -p "$WORK"

if ! test -s "$JAR"; then
  echo "jvm-bridge.jar not built yet - run build_jvm_bridge.sh first"
  exit 0
fi
command -v java >/dev/null || { echo "java not found"; exit 0; }

declare -A PLUGINS
PLUGINS["MovixCloudstream"]="https://github.com/blizzx4644/Movix-cloudstream/raw/refs/heads/main/MovixCloudstream.cs3"
PLUGINS["WiflixProvider"]="https://raw.githubusercontent.com/mouradchaouche/cloudstream-frenchrepo/main/Build/WiflixProvider.cs3"

TOTAL=0
OKCOUNT=0

for NAME in "${!PLUGINS[@]}"; do
  URL="${PLUGINS[$NAME]}"
  DEST="$WORK/${NAME}.cs3"
  TOTAL=$((TOTAL + 1))

  echo "======================================================"
  echo "Plugin : $NAME"
  echo "Query  : $QUERY"
  echo "------------------------------------------------------"

  if ! curl -fsSL --max-time 25 -o "$DEST" "$URL"; then
    echo "DOWNLOAD FAILED - skipping"
    continue
  fi
  echo "Downloaded: $(wc -c < "$DEST") bytes"

  REQ="{\"id\":\"search-${NAME}\",\"action\":\"search\",\"pluginPath\":\"${DEST}\",\"query\":\"${QUERY}\"}"
  RESPONSE=$(printf '%s\n' "$REQ" '{"action":"quit"}' \
    | timeout 180 java -jar "$JAR" 2>"$WORK/${NAME}.stderr" | head -n1)

  if [ -z "$RESPONSE" ]; then
    echo "NO RESPONSE - bridge stderr tail:"
    tail -n 25 "$WORK/${NAME}.stderr" 2>/dev/null || true
    continue
  fi

  python3 - "$RESPONSE" "$NAME" <<'PY'
import json, sys
raw, name = sys.argv[1], sys.argv[2]
try:
    p = json.loads(raw)
except Exception as e:
    print(f"  PARSE ERROR: {e}")
    print(f"  raw: {raw[:400]}")
    sys.exit(1)

r = p.get("result") or {}
print(f"  stage        : {r.get('stage','?')}")
print(f"  instantiated : {r.get('instantiated', False)}")
print(f"  providers    : {r.get('providerCount','?')}")
print(f"  extractors   : {r.get('extractorCount','?')}")
for prov in (r.get("providers") or [])[:5]:
    print(f"    - {prov.get('name')} ({prov.get('mainUrl')}) lang={prov.get('lang')}")

if r.get("stage") == "searched":
    results = r.get("results") or []
    print(f"  search({name}) -> {len(results)} results in {r.get('searchMs','?')}ms")
    for item in results[:8]:
        print(f"    * {item.get('name')}  [{item.get('type')}]  {item.get('url')}")
    sys.exit(0 if results else 1)

missing = r.get("missingClass")
if missing:
    print(f"  MISSING CLASS: {missing}  <-- add this mock")
err = r.get("error") or (p.get("error") or {}).get("message")
if err:
    print(f"  error        : {err}")
for c in (r.get("causes") or []):
    print(f"  caused by    : {c}")
trace = r.get("trace")
if trace:
    print("  --- trace (head) ---")
    for line in trace.splitlines()[:18]:
        print("    " + line)
sys.exit(1)
PY
  if [ $? -eq 0 ]; then OKCOUNT=$((OKCOUNT + 1)); fi
done

echo "======================================================"
echo "SEARCH SUMMARY: $OKCOUNT / $TOTAL plugins returned results"
echo "======================================================"
exit 0
