import math
import os
import struct
import zlib

OUT_DIR = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "src-tauri", "icons")
os.makedirs(OUT_DIR, exist_ok=True)


def make_png(width, height, rgba_bytes):
    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    raw = bytearray()
    stride = width * 4
    for y in range(height):
        raw.append(0)
        raw.extend(rgba_bytes[y * stride : (y + 1) * stride])

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def inside_shield(nx, ny):
    # nx, ny in [-1, 1]
    if ny < -0.82 or ny > 0.88:
        return False
    # Top arch slightly curved
    top_y = -0.82 + 0.14 * (nx * nx)
    if ny < top_y:
        return False
    if ny <= 0.05:
        half_w = 0.72
    else:
        t = (ny - 0.05) / (0.88 - 0.05)
        half_w = 0.72 * (1.0 - (t ** 1.55))
    return abs(nx) <= half_w


def render_shield(size):
    buf = bytearray(size * size * 4)
    for y in range(size):
        for x in range(size):
            # 2x2 supersampling
            r_acc = g_acc = b_acc = a_acc = 0.0
            for sy in (0.25, 0.75):
                for sx in (0.25, 0.75):
                    nx = ((x + sx) / size) * 2.0 - 1.0
                    ny = ((y + sy) / size) * 2.0 - 1.0
                    outer = inside_shield(nx, ny)
                    inner = inside_shield(nx * 1.18, ny * 1.16 - 0.01)
                    if outer:
                        if not inner:
                            # Crisp light border
                            r, g, b, a = 240, 240, 245, 255
                        else:
                            # Dark fill with subtle emerald glow at bottom
                            t = (ny + 1.0) * 0.5
                            r = int(18 + 8 * t)
                            g = int(24 + 34 * t)
                            b = int(26 + 20 * t)
                            a = 255
                        r_acc += r
                        g_acc += g
                        b_acc += b
                        a_acc += a
            idx = (y * size + x) * 4
            buf[idx] = int(r_acc / 4)
            buf[idx + 1] = int(g_acc / 4)
            buf[idx + 2] = int(b_acc / 4)
            buf[idx + 3] = int(a_acc / 4)
    return bytes(buf)


def make_ico(png_entries):
    # png_entries: list of (size, png_bytes)
    header = struct.pack("<HHH", 0, 1, len(png_entries))
    offset = 6 + 16 * len(png_entries)
    dirs = bytearray()
    blobs = bytearray()
    for size, data in png_entries:
        w = 0 if size >= 256 else size
        h = 0 if size >= 256 else size
        dirs.extend(struct.pack("<BBBBHHII", w, h, 0, 0, 1, 32, len(data), offset))
        offset += len(data)
        blobs.extend(data)
    return header + bytes(dirs) + bytes(blobs)


png32 = make_png(32, 32, render_shield(32))
png128 = make_png(128, 128, render_shield(128))
png256 = make_png(256, 256, render_shield(256))

with open(os.path.join(OUT_DIR, "32x32.png"), "wb") as f:
    f.write(png32)
with open(os.path.join(OUT_DIR, "128x128.png"), "wb") as f:
    f.write(png128)
with open(os.path.join(OUT_DIR, "icon.png"), "wb") as f:
    f.write(png256)
with open(os.path.join(OUT_DIR, "icon.ico"), "wb") as f:
    f.write(make_ico([(32, png32), (128, png128), (256, png256)]))

print("Icons generated:", os.listdir(OUT_DIR))
