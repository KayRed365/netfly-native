#!/usr/bin/env bash
# Fetch the official Netfly logo (SVG) and rasterize it to app-icon-source.png
# (1024x1024). scripts/make_icon.py gives that file priority over its drawing,
# then `tauri icon` derives every platform size from it.
#
# Source of truth: KayRed365/Player-netfly, public/netfly-logo.svg (512x512).
# Repo-private safe: uses the GitHub contents API with the workflow token when
# available, and the public raw URL / deployed player as fallbacks.
set -u

OUT_SVG="netfly-logo.svg"
OUT_PNG="app-icon-source.png"
rm -f "$OUT_SVG" "$OUT_PNG"

try_fetch() {
  local url="$1"; shift
  curl -fsSL --max-time 30 "$@" "$url" -o "$OUT_SVG" 2>/dev/null || return 1
  # Must really be an SVG (not an HTML error page).
  grep -q '<svg' "$OUT_SVG" 2>/dev/null || { rm -f "$OUT_SVG"; return 1; }
  return 0
}

ok=1
if [ -n "${GH_TOKEN:-}" ]; then
  try_fetch "https://api.github.com/repos/KayRed365/Player-netfly/contents/public/netfly-logo.svg" \
    -H "Authorization: Bearer ${GH_TOKEN}" -H "Accept: application/vnd.github.raw" && ok=0
fi
[ $ok -ne 0 ] && try_fetch "https://raw.githubusercontent.com/KayRed365/Player-netfly/main/public/netfly-logo.svg" && ok=0
[ $ok -ne 0 ] && try_fetch "https://netfly-player.onrender.com/netfly-logo.svg" && ok=0

if [ $ok -ne 0 ]; then
  echo "official logo: download failed, falling back to make_icon.py drawing"
  exit 0
fi
echo "official logo: downloaded $(wc -c < "$OUT_SVG") bytes"

# Rasterize. rsvg-convert is the most faithful (gradients, masks); ImageMagick
# and Inkscape are fallbacks. Transparent background is preserved.
if command -v rsvg-convert >/dev/null 2>&1; then
  rsvg-convert -w 1024 -h 1024 -a -b none "$OUT_SVG" -o "$OUT_PNG" 2>/dev/null || rm -f "$OUT_PNG"
fi
if [ ! -s "$OUT_PNG" ] && command -v magick >/dev/null 2>&1; then
  magick -background none -density 384 "$OUT_SVG" -resize 1024x1024 "$OUT_PNG" 2>/dev/null || rm -f "$OUT_PNG"
fi
if [ ! -s "$OUT_PNG" ] && command -v convert >/dev/null 2>&1; then
  convert -background none -density 384 "$OUT_SVG" -resize 1024x1024 "$OUT_PNG" 2>/dev/null || rm -f "$OUT_PNG"
fi
if [ ! -s "$OUT_PNG" ] && command -v inkscape >/dev/null 2>&1; then
  inkscape "$OUT_SVG" --export-type=png --export-filename="$OUT_PNG" -w 1024 -h 1024 >/dev/null 2>&1 || rm -f "$OUT_PNG"
fi

if [ -s "$OUT_PNG" ]; then
  echo "official logo: rasterized to $OUT_PNG ($(wc -c < "$OUT_PNG") bytes)"
else
  echo "official logo: no rasterizer worked, falling back to make_icon.py drawing"
  rm -f "$OUT_PNG"
fi
exit 0
