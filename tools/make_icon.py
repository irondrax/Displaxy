#!/usr/bin/env python3
"""Erzeugt res/displaxy.ico und res/installer-welcome.bmp (Sonne in Amber) – nur Standardbibliothek.

Gleiche Form wie das Tray-Icon (src/win/tray.rs::sun_coverage).
Aufruf: python3 tools/make_icon.py [ausgabe.ico]
"""

import math
import os
import struct
import sys
import zlib

SIZES = [16, 20, 24, 32, 40, 48, 64, 256]
FILL = (0xFF, 0xB9, 0x00)     # Amber
OUTLINE = (0x4A, 0x30, 0x00)  # dunkles Braun, lesbar auf hell und dunkel
SS = 4                        # Supersampling je Achse


LINUX_SIZES = [16, 24, 32, 48, 64, 128, 256]


def sun_sdf(x: float, y: float) -> float:
    """Vorzeichenbehafteter Abstand zur Sonnenform (Einheit = Icongröße, Mitte = 0,0)."""
    d = math.hypot(x, y) - 0.20
    for i in range(8):
        a = i * math.pi / 4
        dx, dy = math.cos(a), math.sin(a)
        t = min(max(x * dx + y * dy, 0.31), 0.44)
        d = min(d, math.hypot(dx * t - x, dy * t - y) - 0.055)
    return d


def render(n: int) -> list:
    """RGBA-Pixel (oben nach unten) für Größe n."""
    outline = max(1.2 / n, 0.022)
    px = []
    for y in range(n):
        for x in range(n):
            fill = edge = 0
            for sy in range(SS):
                for sx in range(SS):
                    fx = (x + (sx + 0.5) / SS) / n - 0.5
                    fy = (y + (sy + 0.5) / SS) / n - 0.5
                    d = sun_sdf(fx, fy)
                    if d <= 0:
                        fill += 1
                    elif d <= outline:
                        edge += 1
            total = fill + edge
            if total == 0:
                px.append((0, 0, 0, 0))
                continue
            f = fill / total
            rgb = tuple(round(FILL[i] * f + OUTLINE[i] * (1 - f)) for i in range(3))
            px.append(rgb + (round(255 * total / (SS * SS)),))
    return px


def bmp_entry(n: int, px: list) -> bytes:
    """32-bit-DIB (unten nach oben, BGRA) plus leere AND-Maske."""
    header = struct.pack("<IiiHHIIiiII", 40, n, 2 * n, 1, 32, 0, 0, 0, 0, 0, 0)
    rows = []
    for y in reversed(range(n)):
        rows.append(b"".join(struct.pack("BBBB", p[2], p[1], p[0], p[3]) for p in px[y * n:(y + 1) * n]))
    mask_row = b"\x00" * (((n + 31) // 32) * 4)
    return header + b"".join(rows) + mask_row * n


def png_entry(n: int, px: list) -> bytes:
    raw = b"".join(b"\x00" + b"".join(bytes(p) for p in px[y * n:(y + 1) * n]) for y in range(n))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def welcome_bmp(path: str) -> None:
    """Seitenbild für den Installer (164×314, 24 bit): dunkler Hintergrund, große Sonne."""
    w, h, bg = 164, 314, (0x20, 0x20, 0x20)
    sun_n, top = 120, 60
    sun = render(sun_n)
    left = (w - sun_n) // 2
    rows = []
    for y in reversed(range(h)):
        row = bytearray()
        for x in range(w):
            r, g, b = bg
            sx, sy = x - left, y - top
            if 0 <= sx < sun_n and 0 <= sy < sun_n:
                pr, pg, pb, pa = sun[sy * sun_n + sx]
                a = pa / 255
                r, g, b = (round(pr * a + r * (1 - a)), round(pg * a + g * (1 - a)), round(pb * a + b * (1 - a)))
            row += bytes((b, g, r))
        row += b"\x00" * ((4 - len(row) % 4) % 4)
        rows.append(bytes(row))
    data = b"".join(rows)
    info = struct.pack("<IiiHHIIiiII", 40, w, h, 1, 24, 0, len(data), 2835, 2835, 0, 0)
    head = struct.pack("<2sIHHI", b"BM", 14 + len(info) + len(data), 0, 0, 14 + len(info))
    with open(path, "wb") as f:
        f.write(head + info + data)
    print(f"{path}: {w}×{h}")


def main() -> None:
    out = sys.argv[1] if len(sys.argv) > 1 else "res/displaxy.ico"
    welcome_bmp(out.rsplit("/", 1)[0] + "/installer-welcome.bmp" if "/" in out else "installer-welcome.bmp")
    images = []
    for n in SIZES:
        px = render(n)
        images.append((n, png_entry(n, px) if n >= 256 else bmp_entry(n, px)))
    offset = 6 + 16 * len(images)
    head = struct.pack("<HHH", 0, 1, len(images))
    dirs, blobs = b"", b""
    for n, data in images:
        dim = 0 if n >= 256 else n
        dirs += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
        blobs += data
    with open(out, "wb") as f:
        f.write(head + dirs + blobs)
    print(f"{out}: {len(SIZES)} Größen")
    linux_icons(os.path.join(os.path.dirname(out) or ".", "linux"))


def linux_icons(folder: str) -> None:
    """PNG-Symbole für das hicolor-Thema (Linux-Pakete)."""
    os.makedirs(folder, exist_ok=True)
    for n in LINUX_SIZES:
        path = os.path.join(folder, f"displaxy-{n}.png")
        with open(path, "wb") as f:
            f.write(png_entry(n, render(n)))
    print(f"{folder}: PNG {LINUX_SIZES}")


if __name__ == "__main__":
    main()
