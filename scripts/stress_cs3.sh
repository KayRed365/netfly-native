#!/usr/bin/env bash
# Stress-test the JVM bridge against the four big CloudStream plugin families.
#
#   1. Torrent wrapper   -> TorraStream  (Torrentio/MediaFusion JSON -> magnets)
#   2. OTT / Cloudflare  -> NetMirror    (session cookies, cf challenge)
#   3. Rich model+config -> CineStream   (ProviderRegistry + Settings)
#   4. Classic scraper   -> Movix        (HTML + Voe/Dood/Filemoon/Uqload)
#
# Each target is resolved from its REAL repo.json / plugins.json when possible;
# a direct https://.../*.cs3 URL is also accepted and used as-is. The script is
# intentionally non-fatal (exit 0): its job is to print the next missing class
# per family so the mocks can be completed, not to break CI.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
JAR="$ROOT/src-tauri/resources/jvm-bridge.jar"
WORK="${RUNNER_TEMP:-/tmp}/cs3-stress"
QUERY="${1:-Vikings}"
mkdir -p "$WORK"

if ! test -s "$JAR"; then echo "jvm-bridge.jar not built yet"; exit 0; fi
command -v java >/dev/null || { echo "java not found"; exit 0; }
command -v python3 >/dev/null || { echo "python3 not found"; exit 0; }

# family|plugin-name-regex|repo.json url or direct .cs3 url
#   - NetMirror's Netflix.json lives on the `builds` branch, not `main` (404).
#   - Movix is shipped from blizzx4644/Movix-cloudstream, not from Phisher.
TARGETS=(
  "torrent|TorraStream|https://raw.githubusercontent.com/phisher98/cloudstream-extensions-phisher/refs/heads/builds/repo.json"
  "ott|NetMirror|https://raw.githubusercontent.com/Sushan64/NetMirror-Extension/builds/Netflix.json"
  "richmodel|CineStream|https://raw.githubusercontent.com/SaurabhKaperwan/CSX/builds/CS.json"
  "scraper|MovixCloudstream|https://github.com/blizzx4644/Movix-cloudstream/raw/refs/heads/main/MovixCloudstream.cs3"
)

resolve_cs3() {
  local repo_url="$1" want="$2"
  python3 - "$repo_url" "$want" <<'PY'
import json, sys, urllib.request
repo_url, want = sys.argv[1], sys.argv[2].lower()

# Direct URL short-circuit.
if repo_url.lower().endswith(".cs3"):
    print(repo_url); sys.exit(0)

def fetch(u):
    req = urllib.request.Request(u, headers={"User-Agent": "netfly-stress/1.0"})
    with urllib.request.urlopen(req, timeout=25) as r:
        return r.read().decode("utf-8", "replace")

def base_of(u):
    return u.rsplit("/", 1)[0]

try:
    repo = json.loads(fetch(repo_url))
except Exception as e:
    print(f"ERR repo.json: {e}", file=sys.stderr); sys.exit(0)

lists = repo.get("pluginLists") if isinstance(repo, dict) else None
candidates = []
if lists:
    for lu in lists:
        try: candidates.append((lu, json.loads(fetch(lu))))
        except Exception as e: print(f"skip list {lu}: {e}", file=sys.stderr)
else:
    candidates.append((repo_url, repo))

for list_url, data in candidates:
    items = data if isinstance(data, list) else data.get("plugins", [])
    for p in items:
        name = str(p.get("internalName") or p.get("name") or "")
        if want in name.lower():
            url = p.get("url") or ""
            if url and not url.startswith("http"):
                url = base_of(list_url) + "/" + url.lstrip("./")
            if url:
                print(url); sys.exit(0)
print("", end="")
PY
}

run_family() {
  local family="$1" want="$2" repo="$3"
  echo "======================================================"
  echo "FAMILY : $family   (target: $want)"
  echo "repo   : $repo"
  echo "------------------------------------------------------"

  local cs3_url; cs3_url="$(resolve_cs3 "$repo" "$want" 2>>"$WORK/$family.resolve.err")"
  if [ -z "$cs3_url" ]; then
    echo "  UNRESOLVED: no plugin matching '$want' in repo (see resolve.err)"
    tail -n 3 "$WORK/$family.resolve.err" 2>/dev/null | sed 's/^/    /' || true
    echo "  >>> $family: SKIPPED (plugin not published here right now)"
    return 1
  fi
  echo "  resolved -> $cs3_url"

  local dest="$WORK/$family.cs3"
  if ! curl -fsSL --max-time 30 -o "$dest" "$cs3_url"; then
    echo "  DOWNLOAD FAILED"; echo "  >>> $family: SKIPPED"; return 1
  fi
  echo "  downloaded $(wc -c < "$dest") bytes"

  local req resp
  req="{\"id\":\"stress-$family\",\"action\":\"search\",\"pluginPath\":\"$dest\",\"query\":\"$QUERY\"}"
  resp="$(printf '%s\n' "$req" '{"action":"quit"}' \
    | timeout 180 java -jar "$JAR" 2>"$WORK/$family.stderr" | head -n1)"

  if [ -z "$resp" ]; then
    echo "  NO RESPONSE — bridge stderr tail:"; tail -n 20 "$WORK/$family.stderr" | sed 's/^/    /'
    echo "  >>> $family: NOT YET"; return 1
  fi

  python3 - "$resp" "$family" "$QUERY" <<'PY'
import json, sys
raw, family, query = sys.argv[1], sys.argv[2], sys.argv[3]
try: p = json.loads(raw)
except Exception as e: print(f"  PARSE ERROR: {e}"); print(f"  raw: {raw[:300]}"); sys.exit(1)
r = p.get("result") or {}
print(f"  stage      : {r.get('stage','?')}   providers={r.get('providerCount','?')}")
if r.get("stage") == "searched":
    res = r.get("results") or []
    print(f"  search(\"{query}\") -> {len(res)} results in {r.get('searchMs','?')}ms   [{family}]")
    magnets = [x for x in res if str(x.get('url','')).startswith('magnet:')]
    if magnets: print(f"  magnets    : {len(magnets)} (torrent family confirmed)")
    for item in res[:6]:
        print(f"    * {item.get('name')}  [{item.get('type')}]  {str(item.get('url'))[:70]}")
    sys.exit(0 if res else 1)
miss = r.get("missingClass")
if miss: print(f"  MISSING CLASS: {miss}  <-- add this mock")
err = r.get("error") or (p.get("error") or {}).get("message")
if err: print(f"  error      : {err}")
for c in (r.get("causes") or [])[:3]: print(f"  caused by  : {c}")
sys.exit(1)
PY
  return $?
}

PASS=0; TOTAL=0
declare -a SUMMARY
for t in "${TARGETS[@]}"; do
  IFS='|' read -r fam want repo <<< "$t"
  TOTAL=$((TOTAL + 1))
  if run_family "$fam" "$want" "$repo"; then PASS=$((PASS + 1)); SUMMARY+=("$fam: OK"); else SUMMARY+=("$fam: not yet"); fi
done

echo "======================================================"
echo "STRESS SUMMARY: $PASS / $TOTAL families returned results for \"$QUERY\""
for s in "${SUMMARY[@]}"; do echo "  - $s"; done
echo "======================================================"
exit 0
