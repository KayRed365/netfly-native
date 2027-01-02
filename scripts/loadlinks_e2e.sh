#!/usr/bin/env bash
# End-to-end extraction proof on a REAL plugin, the exact chain a user hits:
#   1. search(query)          -> show url
#   2. load(showUrl)          -> episode/movie `data`
#   3. loadLinks(data)        -> direct streams emitted by the extractors
#
# Prints every `[extractor] host (Impl) -> url` line the bridge logs on stderr,
# then a summary. Exit code:
#   0  at least one direct URL and one progressive extractor-link event were emitted (reachability/playback not tested)
#   2  the chain ran but nothing playable came back (network/geo, not code)
#   1  the bridge itself failed (missing class/method, crash) -> code to fix
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
JAR="$ROOT/src-tauri/resources/jvm-bridge.jar"
WORK="${RUNNER_TEMP:-/tmp}/cs3-loadlinks"
QUERY="${1:-Vikings}"
mkdir -p "$WORK"

test -s "$JAR" || { echo "jvm-bridge.jar not built"; exit 1; }

# JVM linkage errors = our mocks are incomplete, never a network problem.
LINKAGE_RE='NoSuchMethodError|NoClassDefFoundError|ClassNotFoundException|AbstractMethodError|IncompatibleClassChangeError|NoSuchFieldError|UnsatisfiedLinkError'

PLUGINS=(
  "Movix|https://github.com/blizzx4644/Movix-cloudstream/raw/refs/heads/main/MovixCloudstream.cs3"
)

# Keep one bridge process alive for the complete search -> load -> loadLinks
# chain. Starting a fresh JVM for each action adds startup/classloader cost and
# does not represent the persistent native app bridge.
coproc BRIDGE { java -jar "$JAR" 2>"$WORK/bridge.stderr"; }
BRIDGE_READ="${BRIDGE[0]}"
BRIDGE_WRITE="${BRIDGE[1]}"
BRIDGE_PID_LOCAL="$BRIDGE_PID"
RESPONSE=""
bridge_call() {
  printf '%s\n' "$1" >&"$BRIDGE_WRITE" || return 1
  STREAMED_LINK_EVENTS=0
  local line
  while IFS= read -r -t 240 line <&"$BRIDGE_READ"; do
    if [[ "$line" == *'"event":"load-link"'* ]]; then
      STREAMED_LINK_EVENTS=$((STREAMED_LINK_EVENTS + 1))
      continue
    fi
    RESPONSE="$line"
    return 0
  done
  echo "bridge returned no final response (stderr: $WORK/bridge.stderr)" >&2
  return 1
}

jget() { python3 -c "import json,sys; d=json.loads(sys.argv[1]); r=d.get('result') or {}; print(eval(sys.argv[2]))" "$1" "$2" 2>/dev/null; }

linkage_in() {
  # $1 = response JSON. Bridge stderr is shared for the persistent JVM.
  local hit
  hit="$(printf '%s' "$1" | grep -oE "($LINKAGE_RE)[^\"]{0,200}" | head -n1)"
  [ -z "$hit" ] && hit="$(grep -oE "($LINKAGE_RE).{0,200}" "$WORK/bridge.stderr" 2>/dev/null | head -n1)"
  printf '%s' "$hit"
}

OVERALL=2
for entry in "${PLUGINS[@]}"; do
  IFS='|' read -r NAME URL <<< "$entry"
  DEST="$WORK/$NAME.cs3"
  echo "======================================================"
  echo "PLUGIN $NAME  query=\"$QUERY\""
  curl -fsSL --retry 3 --max-time 40 -o "$DEST" "$URL" || { echo "  download failed"; continue; }

  T0="$(date +%s%3N)"
  bridge_call "{\"id\":\"s\",\"action\":\"search\",\"pluginPath\":\"$DEST\",\"query\":\"$QUERY\"}" || { echo "  search bridge call failed"; OVERALL=1; continue; }
  R1="$RESPONSE"
  echo "  [timing] search: $(( $(date +%s%3N) - T0 ))ms"
  N="$(jget "$R1" "len(r.get('results') or [])")"
  echo "  [1] search(\"$QUERY\") -> ${N:-0} results"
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

  T0="$(date +%s%3N)"
  bridge_call "{\"id\":\"l\",\"action\":\"load\",\"pluginPath\":\"$DEST\",\"url\":\"$SHOW\"}" || { echo "  load bridge call failed"; OVERALL=1; continue; }
  R2="$RESPONSE"
  echo "  [timing] load: $(( $(date +%s%3N) - T0 ))ms"
  echo "  [2] load() -> kind=$(jget "$R2" "r.get('kind')")  episodes=$(jget "$R2" "r.get('episodeCount')")  title=$(jget "$R2" "r.get('title')")"
  LK="$(linkage_in "$R2")"
  [ -n "$LK" ] && { echo "      BRIDGE LINKAGE ERROR in load(): $LK"; OVERALL=1; continue; }
  MISS="$(jget "$R2" "r.get('missingClass')")"
  [ -n "$MISS" ] && [ "$MISS" != "None" ] && { echo "      MISSING CLASS: $MISS"; OVERALL=1; continue; }
  DATA="$(jget "$R2" "r.get('playableData') or ''")"
  if [ -z "$DATA" ] || [ "$DATA" = "None" ]; then
    echo "      error: $(jget "$R2" "r.get('error')")"; continue
  fi
  echo "      data: ${DATA:0:140}"

  REQ3="$(python3 -c 'import json,sys; print(json.dumps({"id":"ll","action":"loadLinks","pluginPath":sys.argv[1],"data":sys.argv[2]}))' "$DEST" "$DATA")"
  T0="$(date +%s%3N)"
  bridge_call "$REQ3" || { echo "  loadLinks bridge call failed"; OVERALL=1; continue; }
  R3="$RESPONSE"
  echo "  [timing] loadLinks: $(( $(date +%s%3N) - T0 ))ms"
  echo "  [timing] streamed extractor-link events: $STREAMED_LINK_EVENTS"
  echo "  [3] loadLinks() extractor log:"
  grep -E '^\[extractor\]' "$WORK/bridge.stderr" | sed 's/^/      /' | head -n 40 || true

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
  LK3="$(linkage_in "$R3")"
  if [ -n "$LK3" ]; then
    echo "      BRIDGE LINKAGE ERROR in loadLinks(): $LK3"
    OVERALL=1
  fi
  if [ "$(cat /tmp/ll_missing 2>/dev/null)" = "1" ]; then OVERALL=1; fi
  if [ "$OVERALL" != "1" ] && [ "$(cat /tmp/ll_direct 2>/dev/null || echo 0)" -gt 0 ] && [ "${STREAMED_LINK_EVENTS:-0}" -gt 0 ]; then OVERALL=0; fi
done

# End the persistent bridge only after all three stages have completed.
printf '%s\n' '{"action":"quit"}' >&"$BRIDGE_WRITE" 2>/dev/null || true
exec {BRIDGE_WRITE}>&-
exec {BRIDGE_READ}<&-
for attempt in 1 2 3 4 5; do
  kill -0 "$BRIDGE_PID_LOCAL" 2>/dev/null || break
  sleep 1
done
kill "$BRIDGE_PID_LOCAL" 2>/dev/null || true
wait "$BRIDGE_PID_LOCAL" 2>/dev/null || true

echo "======================================================"
echo "NOTE: this proves plugin search/load/loadLinks output only; it does NOT prove HTTP reachability or video playback."
case $OVERALL in
  0) echo "LOADLINKS VERDICT: EXTRACTION PASS (direct URL emitted; reachability/playback unverified)";;
  1) echo "LOADLINKS VERDICT: BRIDGE ERROR (missing class/method / crash) - code fix required";;
  *) echo "LOADLINKS VERDICT: EXTRACTION FAIL (no direct URL or no progressive link event)";;
esac
exit $OVERALL
