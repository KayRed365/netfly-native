#!/usr/bin/env python3
"""Small deterministic HTTP/Range fixture server for Android player instrumentation E2E."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import argparse

class Handler(BaseHTTPRequestHandler):
    fixture = None

    def do_HEAD(self):
        self._serve(head=True)

    def do_GET(self):
        self._serve(head=False)

    def _serve(self, head):
        if self.path.split("?", 1)[0] != "/fixture.mp4":
            self.send_error(404)
            return
        size = self.fixture.stat().st_size
        start, end, status = 0, size - 1, 200
        raw = self.headers.get("Range")
        if raw:
            try:
                unit, span = raw.split("=", 1)
                if unit.strip().lower() != "bytes":
                    raise ValueError("unsupported range unit")
                left, right = span.split("-", 1)
                if left:
                    start = int(left)
                    end = int(right) if right else size - 1
                else:
                    suffix = int(right)
                    start, end = max(0, size - suffix), size - 1
                if start < 0 or end < start or start >= size:
                    self.send_response(416)
                    self.send_header("Content-Range", f"bytes */{size}")
                    self.end_headers()
                    return
                end = min(end, size - 1)
                status = 206
            except Exception:
                self.send_error(400, "invalid Range")
                return
        length = end - start + 1
        self.send_response(status)
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Type", "video/mp4")
        self.send_header("Content-Length", str(length))
        if status == 206:
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        self.end_headers()
        if not head:
            with self.fixture.open("rb") as stream:
                stream.seek(start)
                remaining = length
                while remaining:
                    chunk = stream.read(min(64 * 1024, remaining))
                    if not chunk:
                        break
                    self.wfile.write(chunk)
                    remaining -= len(chunk)

    def log_message(self, fmt, *args):
        print("[ANDROID_RANGE_FIXTURE] " + fmt % args, flush=True)

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--file", required=True, type=Path)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=18765)
    args = parser.parse_args()
    if not args.file.is_file():
        raise SystemExit(f"fixture missing: {args.file}")
    Handler.fixture = args.file
    print(f"[ANDROID_RANGE_FIXTURE] listening={args.host}:{args.port} size={args.file.stat().st_size}", flush=True)
    ThreadingHTTPServer((args.host, args.port), Handler).serve_forever()

if __name__ == "__main__":
    main()
