"""Generates the Netfly app icon for `tauri icon`.

The artwork is the one from the PWA (netfly-pwa, INSTRUCTION/netfly_desktop.svg):
a rounded square filled with the gold gradient #F6DDA0 -> #C9993F and a dark
#1a1306 "N" on top, same corner radius ratio (28%) as the navbar badge.

No external dependency: the PNG is written byte by byte, so the CI does not
need Pillow or cairosvg on either runner.

If a real 1024x1024 `app-icon-source.png` is dropped at the repo root it wins
over this drawing.
"""
import math
import os
import struct
import zlib

if os.path.exists("app-icon-source.png"):
    import shutil

    shutil.copyfile("app-icon-source.png", "app-icon.png")
    print("using app-icon-source.png")
    raise SystemExit(0)

# 1024 so `tauri icon` downscales instead of upscaling (sharper small sizes).
W = H = 1024
SS = 2  # supersampling factor for anti-aliasing

# DA Netfly, taken from netfly_desktop.svg
GOLD_HI = (0xF6, 0xDD, 0xA0)
GOLD_LO = (0xC9, 0x99, 0x3F)
INK = (0x1A, 0x13, 0x06)
CLEAR = (0, 0, 0, 0)
RADIUS = int(W * 0.28)  # navbar badge: rx 9.52 on 34px = 0.28


def chunk(tag: bytes, data: bytes) -> bytes:
    body = tag + data
    return (
        struct.pack(">I", len(data))
        + body
        + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)
    )


def gold_at(x: float, y: float):
    """linearGradient id="gold" x1=0 y1=0 x2=1 y2=1 -> diagonal interpolation."""
    t = max(0.0, min(1.0, (x / W + y / H) / 2))
    return tuple(round(GOLD_HI[i] + (GOLD_LO[i] - GOLD_HI[i]) * t) for i in range(3))


def in_rounded_square(x: float, y: float) -> bool:
    cx = min(max(x, RADIUS), W - RADIUS)
    cy = min(max(y, RADIUS), H - RADIUS)
    return (x - cx) ** 2 + (y - cy) ** 2 <= RADIUS * RADIUS


# Geometry of the N, proportional to the canvas.
STEM = 0.105 * W           # stem width
L0 = 0.255 * W             # left stem, left edge
L1 = L0 + STEM
R1 = 0.745 * W             # right stem, right edge
R0 = R1 - STEM
TOP = 0.265 * H
BOT = 0.735 * H


def in_n(x: float, y: float) -> bool:
    if not (TOP <= y <= BOT):
        return False
    if L0 <= x <= L1 or R0 <= x <= R1:
        return True
    # Diagonal: a thick segment from the top of the left stem to the bottom of
    # the right one. Distance to the segment keeps the stroke constant.
    ax, ay = L1, TOP
    bx, by = R0, BOT
    dx, dy = bx - ax, by - ay
    t = ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)
    t = max(0.0, min(1.0, t))
    px, py = ax + t * dx, ay + t * dy
    # Half width measured perpendicular to the segment.
    half = STEM / 2 * math.hypot(dx, dy) / abs(dy) if dy else STEM / 2
    return math.hypot(x - px, y - py) <= half * abs(dy) / math.hypot(dx, dy)


rows = bytearray()
step = 1.0 / SS
samples = SS * SS
for y in range(H):
    rows.append(0)  # PNG filter byte: none
    for x in range(W):
        inside = 0
        on_n = 0
        for sy in range(SS):
            for sx in range(SS):
                fx = x + (sx + 0.5) * step
                fy = y + (sy + 0.5) * step
                if in_rounded_square(fx, fy):
                    inside += 1
                    if in_n(fx, fy):
                        on_n += 1
        if inside == 0:
            rows += bytes(CLEAR)
            continue
        alpha = round(255 * inside / samples)
        g = gold_at(x + 0.5, y + 0.5)
        k = on_n / inside
        rgb = tuple(round(g[i] + (INK[i] - g[i]) * k) for i in range(3))
        rows += bytes((rgb[0], rgb[1], rgb[2], alpha))

png = b"\x89PNG\r\n\x1a\n"
png += chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 6, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(bytes(rows), 9))
png += chunk(b"IEND", b"")

with open("app-icon.png", "wb") as f:
    f.write(png)
print(f"app-icon.png written: {W}x{H}, {len(png)} bytes")
