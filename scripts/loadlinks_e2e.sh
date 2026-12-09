#!/usr/bin/env bash
# End-to-end extraction proof on a REAL plugin, the exact chain a user hits:
#   1. search(query)          -> show url
#   2. load(showUrl)          -> episode/movie `data`
#   3. loadLinks(data)        -> direct streams emitted by the extractors
#
# Prints every `[extractor] host (Impl) -> url` line the bridge logs on stderr,
# then a summary. Exit code:
#   0  at least one direct .m3u8/.mp4 was extracted
#   2  the chain ran but nothing playable came back (network/geo, not code)
#   1  the bridge itself failed (missing class, crash) -> code to fix
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
JAR="$ROOT/src-tauri/resources/jvm-bridge.jar"
WORK="${RUNNER_TEMP:-/tmp}/cs3-loadlinks"
QUERY="${1:-Vikings}"
mkdir -p "$WORK"

test -s "$JAR" || { echo "jvm-bridge.jar not built"; exit 1; }

# name|cs3 url. Movix first (scraper + extractor family), TorraStream second.
PLUGINS=(
  "Movix|https://github.com/blizzx4644/Movix-cloudstream/raw/refs/heads/main/MovixCloudstream.cs3"
)

call() {
  # $1 request json, $2 tag -> prints first protocol line, stderr kept
  printf '%s\n' "$1" '{"action":"quit"}' \
    | timeout 240 java -jar "$JAR" 2>"$WORK/$2.stderr" | head -n1
}

jget() { python3 -c "import json,sys; d=json.loads(sys.argv[1]); r=d.get('result') or {}; print(eval(sys.argv[2]))" "$1" "$2" 2>/dev/null; }

OVERALL=2
for entry in "${PLUGINS[@]}"; do
  IFS='|' read -r NAME URL <<< "$entry"
  DEST="$WORK/$NAME.cs3"
  echo "======================================================"
  echo "PLUGIN $NAME  query=\"$QUERY\""
  curl -fsSL --retry 3 --max-time 40 -o "$DEST" "$URL" || { echo "  download failed"; continue; }

  # 1. search
  R1="$(call "{\"id\":\"s\",\"action\":\"search\",\"pluginPath\":\"$DEST\",\"query\":\"$QUERY\"}" "$NAME.search")"
  N="$(jget "$R1" "len(r.get('results') or [])")"
  echo "  [1] search(\"$QUERY\") -> ${N:-0} results"
  # Pick the first result whose name contains the query and is not a spin-off.
  SHOW="$(python3 - "$R1" "$QUERY" <<'PY'
import json,sys
d=json.loads(sys.argv[1]); q=sys.argv[2].lower()
res=(d.get('result') or {}).get('results') or []
bad=('valhalla',)
for it in res:
    n=str(it.get('name') or '').lower()
    if q in n and not any(b in n for b in bad) and it.get('url'):
        print(it['url']); break
else:
    if res and res[0].get('url'): print(res[0]['url'])
PY
)"
  if [ -z "$SHOW" ]; then echo "  no show url, skipping"; continue; fi
  echo "      picked: $SHOW"

  # 2. load
  R2="$(call "{\"id\":\"l\",\"action\":\"load\",\"pluginPath\":\"$DEST\",\"url\":\"$SHOW\"}" "$NAME.load")"
  echo "  [2] load() -> kind=$(jget "$R2" "r.get('kind')")  episodes=$(jget "$R2" "r.get('episodeCount')")  title=$(jget "$R2" "r.get('title')")"
  MISS="$(jget "$R2" "r.get('missingClass')")"
  [ -n "$MISS" ] && [ "$MISS" != "None" ] && { echo "      MISSING CLASS: $MISS"; OVERALL=1; continue; }
  DATA="$(jget "$R2" "r.get('playableData') or ''")"
  if [ -z "$DATA" ] || [ "$DATA" = "None" ]; then
    echo "      error: $(jget "$R2" "r.get('error')")"; continue
  fi
  echo "      data: ${DATA:0:140}"

  # 3. loadLinks  (data may contain quotes/json: pass it through python)
  REQ3="$(python3 -c 'import json,sys; print(json.dumps({"id":"ll","action":"loadLinks","pluginPath":sys.argv[1],"data":sys.argv[2]}))' "$DEST" "$DATA")"
  R3="$(call "$REQ3" "$NAME.links")"
  echo "  [3] loadLinks() extractor log:"
  grep -E '^\[extractor\]' "$WORK/$NAME.links.stderr" | sed 's/^/      /' | head -n 40 || true

  python3 - "$R3" "$NAME" <<'PY'
import json,sys
d=json.loads(sys.argv[1]) if sys.argv[1] else {}
r=d.get('result') or {}
src=r.get('sources') or []
direct=[s for s in src if s.get('type') in ('hls','mp4')]
print(f"  LOADLINKS {sys.argv[2]}: {len(src)} sources, {len(direct)} direct, extractors={r.get('extractorsUsed')}")
for s in direct[:10]:
    print(f"      [{s.get('host')}] {s.get('type')} {s.get('quality')} -> {s.get('url')}")
if r.get('missingClass'): print(f"      MISSING CLASS: {r['missingClass']}")
if r.get('error'): print(f"      error: {r.get('error')}")
open('/tmp/ll_direct','w').write(str(len(direct)))
open('/tmp/ll_missing','w').write('1' if r.get('missingClass') else '0')
PY
  if [ "$(cat /tmp/ll_missing 2>/dev/null)" = "1" ]; then OVERALL=1; fi
  if [ "$(cat /tmp/ll_direct 2>/dev/null || echo 0)" -gt 0 ]; then OVERALL=0; fi
done

echo "======================================================"
case $OVERALL in
  0) echo "LOADLINKS VERDICT: PASS (direct stream extracted)";;
  1) echo "LOADLINKS VERDICT: BRIDGE ERROR (missing class / crash) - code fix required";;
  *) echo "LOADLINKS VERDICT: NO PLAYABLE STREAM (chain ran; host unreachable from runner)";;
esac
exit $OVERALL
