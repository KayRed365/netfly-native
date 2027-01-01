#!/usr/bin/env python3
"""Small deterministic HTTP/1.1 range server for the Windows mpv CI smoke test."""
from __future__ import annotations

import argparse
import mimetypes
import re
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def build_handler(file_path: Path):
    size = file_path.stat().st_size
    mime = mimetypes.guess_type(file_path.name)[0] or "application/octet-stream"

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def _serve(self, head_only: bool) -> None:
            range_header = self.headers.get("Range")
            start, end, status = 0, size - 1, 200

            if range_header:
                match = re.fullmatch(r"bytes=(\\d*)-(\\d*)", range_header.strip(), re.I)
                if not match or (not match.group(1) and not match.group(2)):
                    self.send_error(416, "Invalid Range")
                    return
                if match.group(1):
                    start = int(match.group(1))
                    end = int(match.group(2)) if match.group(2) else size - 1
                else:
                    suffix = int(match.group(2))
                    start = max(0, size - suffix)
                    end = size - 1
                if start >= size or end < start:
                    self.send_response(416)
                    self.send_header("Content-Range", f"bytes */{size}")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                end = min(end, size - 1)
                status = 206

            length = end - start + 1
            self.send_response(status)
            self.send_header("Content-Type", mime)
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Content-Length", str(length))
            self.send_header("Connection", "close")
            if status == 206:
                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            self.end_headers()

            if not head_only:
                with file_path.open("rb") as source:
                    source.seek(start)
                    remaining = length
                    while remaining:
                        chunk = source.read(min(64 * 1024, remaining))
                        if not chunk:
                            break
                        self.wfile.write(chunk)
                        remaining -= len(chunk)

            print(
                f"[mpv-smoke-http] method={'HEAD' if head_only else 'GET'} "
                f"range={range_header!r} status={status} len={length}/{size}",
                flush=True,
            )

        def do_HEAD(self):
            self._serve(True)

        def do_GET(self):
            self._serve(False)

        def log_message(self, fmt, *args):
            print("[mpv-smoke-http] " + (fmt % args), flush=True)

    return Handler


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--file", required=True, type=Path)
    parser.add_argument("--bind", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()
    if not args.file.is_file():
        raise SystemExit(f"fixture not found: {args.file}")
    server = ThreadingHTTPServer((args.bind, args.port), build_handler(args.file))
    server.daemon_threads = True
    print(f"[mpv-smoke-http] serving {args.file.name} on {args.bind}:{args.port} ({args.file.stat().st_size} bytes)", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
