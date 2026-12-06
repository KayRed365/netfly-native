"""Draws the Netfly app icon (a gold N on a dark rounded square) as a
512x512 PNG with no external dependency, for `tauri icon`.

This is a drawn stand-in, not the official artwork: drop a real 1024x1024
app-icon.png at the repo root and the CI will use it instead (see below).
"""
import os
import struct
import zlib

if os.path.exists("app-icon-source.png"):
    import shutil

    shutil.copyfile("app-icon-source.png", "app-icon.png")
    print("using app-icon-source.png")
    raise SystemExit(0)

W = H = 512
GOLD = (212, 175, 55, 255)
BG = (20, 20, 20, 255)
CLEAR = (0, 0, 0, 0)
RADIUS = 96


def chunk(tag: bytes, data: bytes) -> bytes:
    body = tag + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)


def in_rounded_square(x: int, y: int) -> bool:
    cx = min(max(x, RADIUS), W - 1 - RADIUS)
    cy = min(max(y, RADIUS), H - 1 - RADIUS)
    return (x - cx) ** 2 + (y - cy) ** 2 <= RADIUS ** 2


L0, L1 = 0.30 * W, 0.39 * W      # left bar
R0, R1 = 0.61 * W, 0.70 * W      # right bar
TOP, BOT = 0.24 * H, 0.76 * H
THICK = 0.075 * H                # half thickness of the diagonal (vertical)


def in_n(x: int, y: int) -> bool:
    if not (TOP <= y <= BOT):
        return False
    if L0 <= x <= L1 or R0 <= x <= R1:
        return True
    if L1 < x < R0:
        t = (x - L1) / (R0 - L1)
        yc = TOP + t * (BOT - TOP)
        return abs(y - yc) <= THICK
    return False


rows = bytearray()
for y in range(H):
    rows.append(0)
    for x in range(W):
        if not in_rounded_square(x, y):
            rows += bytes(CLEAR)
        elif in_n(x, y):
            rows += bytes(GOLD)
        else:
            rows += bytes(BG)

png = b"\x89PNG\r\n\x1a\n"
png += chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 6, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(bytes(rows), 9))
png += chunk(b"IEND", b"")

with open("app-icon.png", "wb") as f:
    f.write(png)
print("app-icon.png written", len(png), "bytes")
