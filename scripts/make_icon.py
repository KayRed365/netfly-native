"""Writes a 512x512 placeholder PNG (no external deps) for `tauri icon`."""
import struct
import zlib

W = H = 512


def chunk(tag: bytes, data: bytes) -> bytes:
    body = tag + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)


rows = bytearray()
for y in range(H):
    rows.append(0)  # filter type 0
    for x in range(W):
        dx, dy = x - W / 2, y - H / 2
        inside = dx * dx + dy * dy < (W * 0.42) ** 2
        if inside:
            rows += bytes((229, 9, 20, 255))
        else:
            rows += bytes((20, 20, 20, 255))

png = b"\x89PNG\r\n\x1a\n"
png += chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 6, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(bytes(rows), 9))
png += chunk(b"IEND", b"")

with open("app-icon.png", "wb") as f:
    f.write(png)
print("app-icon.png written", len(png), "bytes")
