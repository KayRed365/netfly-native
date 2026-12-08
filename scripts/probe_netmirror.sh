#!/usr/bin/env bash
# Non-fatal probe of the NetMirror "NewTV" API chain, using the exact headers
# the plugin sends (Utils.kt / NewTvBaseProvider.kt). Prints HTTP code + body
# head for each hop so we can tell a dead domain from a changed path/header.
set -uo pipefail
Q="${1:-Vikings}"
UA='Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:136.0) Gecko/20100101 Firefox/136.0 /OS.GatuNewTV v1.0'
H=(-H 'Cache-Control: no-cache, no-store, must-revalidate' -H 'Pragma: no-cache' -H 'Expires: 0'
   -H 'X-Requested-With: NetmirrorNewTV v1.0' -H 'Accept: application/json, text/plain, */*' -A "$UA")

echo "=== NETMIRROR PROBE ==="
DOMS="mobidetect.cc mobiledetects.com mobidetect.app mobidetects.cc mobidetects.live"
API=""
for d in $DOMS; do
  out="$(curl -sS --max-time 15 -w '\nHTTP %{http_code}' "${H[@]}" "https://$d/checknewtv.php" 2>&1)"
  code="$(printf '%s' "$out" | tail -n1)"
  body="$(printf '%s' "$out" | head -n -1 | head -c 200)"
  echo "  $d -> $code  $body"
  tok="$(printf '%s' "$body" | python3 -c 'import sys,json,base64
try:
  j=json.loads(sys.stdin.read()); print(base64.b64decode(j.get("token_hash","")).decode().rstrip("/"))
except Exception: pass' 2>/dev/null)"
  if [ -n "$tok" ] && [ -z "$API" ]; then API="$tok"; fi
done
echo "  resolved API base: ${API:-<none>}"
[ -z "$API" ] && { echo "=== END PROBE (no API base) ==="; exit 0; }

for ott in nf pv hs; do
  out="$(curl -sS --max-time 20 -w '\nHTTP %{http_code}' "${H[@]}" -H "Ott: $ott" \
        "$API/newtv/search.php?s=$Q" 2>&1)"
  echo "  search ott=$ott -> $(printf '%s' "$out" | tail -n1)  $(printf '%s' "$out" | head -n -1 | head -c 160 | tr '\n' ' ')"
done
echo "=== END PROBE ==="
exit 0
