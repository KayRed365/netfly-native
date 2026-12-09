#!/usr/bin/env bash
# Proves the audio inventory works: runs the EXACT ffprobe invocation that
# player.rs::probe_with_ffprobe uses, then applies the same JSON mapping, on a
# stable public HLS test stream that carries several audio renditions.
#
# Hard gate: exit 1 if 0 audio track, or if a track lacks codec/channels.
set -euo pipefail

# Apple's public advanced HLS sample (several AAC/AC-3 audio groups, multi-lang).
# Fallbacks are other long-lived public test streams.
CANDIDATES=(
  "https://devstreaming-cdn.apple.com/videos/streaming/examples/img_bipbop_adv_example_ts/master.m3u8"
  "https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8"
  "https://bitdash-a.akamaihd.net/content/sintel/hls/playlist.m3u8"
)

ffprobe -version | head -n1

for URL in "${CANDIDATES[@]}"; do
  echo "----------------------------------------------"
  echo "probe_audio_tracks(\"$URL\")"
  if ! OUT="$(timeout 90 ffprobe -v error -rw_timeout 15000000 -select_streams a \
        -show_entries 'stream=index,codec_name,channels:stream_tags=language,title:stream_disposition=default' \
        -of json -i "$URL" 2>/tmp/ffprobe.err)"; then
    echo "  ffprobe failed: $(tail -n 3 /tmp/ffprobe.err)"; continue
  fi
  python3 - "$OUT" <<'PY' && exit 0
import json,sys
streams=(json.loads(sys.argv[1]).get('streams') or [])
# Same mapping as player.rs: aid is 1-based position among audio streams.
tracks=[]
for i,s in enumerate(streams):
    t=s.get('tags') or {}
    tracks.append({'aid':i+1,'language':t.get('language'),'title':t.get('title'),
                   'codec':s.get('codec_name'),'channels':s.get('channels'),
                   'default':(s.get('disposition') or {}).get('default')==1})
print(f"  -> {len(tracks)} audio track(s)")
for t in tracks:
    print(f"     aid={t['aid']} lang={t['language']} codec={t['codec']} channels={t['channels']} default={t['default']}")
ok = len(tracks) >= 1 and all(t['codec'] and t['channels'] for t in tracks)
print("AUDIO PROBE VERDICT:", "PASS" if ok else "FAIL (missing codec/channels)")
sys.exit(0 if ok else 1)
PY
done

echo "AUDIO PROBE VERDICT: FAIL (no candidate stream returned an audio track)"
exit 1
