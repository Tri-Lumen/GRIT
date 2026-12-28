#!/usr/bin/env python3
"""Draws the GRIT icon (a 1-bit ordered-dithered sphere) and writes the PNG,
ICO and ICNS files beside this script. Needs Pillow. The outputs are committed,
so CI never runs this."""
import io, math, struct
from pathlib import Path
from PIL import Image

OUT = Path(__file__).resolve().parent
BG, INK, ACCENT = (21, 21, 21, 255), (240, 240, 240, 255), (255, 92, 40, 255)


def bayer(n):
    m = [[0]]
    while len(m) < n:
        s = len(m)
        m = [[4 * m[y % s][x % s] + ((0, 2), (3, 1))[y // s][x // s] for x in range(2 * s)]
             for y in range(2 * s)]
    return [[(v + 0.5) / (n * n) for v in row] for row in m]


def inside(x, y, g):
    """Rounded square with a small transparent margin."""
    u, v = (x + 0.5) / g, (y + 0.5) / g
    margin, r = 0.04, 0.2
    dx = max(margin + r - u, 0, u - (1 - margin - r))
    dy = max(margin + r - v, 0, v - (1 - margin - r))
    return margin <= u <= 1 - margin and margin <= v <= 1 - margin and dx * dx + dy * dy <= r * r


def draw(g):
    """The icon on a g x g grid of hard pixels."""
    m = bayer(4 if g < 48 else 8)
    n = len(m)
    img = Image.new("RGBA", (g, g), (0, 0, 0, 0))
    for y in range(g):
        for x in range(g):
            if not inside(x, y, g):
                continue
            u, v = (x + 0.5) / g - 0.5, (y + 0.5) / g - 0.5
            nx, ny = u / 0.34, v / 0.34
            d = nx * nx + ny * ny
            colour = BG
            if d <= 1:
                nz = math.sqrt(1 - d)
                light = max(0.0, -0.55 * nx - 0.62 * ny + 0.56 * nz)
                if light ** 1.25 * 1.08 + 0.04 > m[y % n][x % n]:
                    # the brightest cap takes the accent, so the icon is not grey at a glance
                    colour = ACCENT if light > 0.955 else INK
            img.putpixel((x, y), colour)
    return img


def sized(px):
    """Each size is an integer nearest-neighbour multiple of a native grid."""
    grid = {16: 16, 24: 24, 32: 32, 48: 48}.get(px, 64)
    return draw(grid).resize((px, px), Image.NEAREST)


def png(img):
    b = io.BytesIO()
    img.save(b, "PNG", optimize=True)
    return b.getvalue()


def main():
    images = {px: sized(px) for px in (16, 24, 32, 48, 64, 128, 256, 512, 1024)}
    for px, img in images.items():
        (OUT / f"grit-{px}.png").write_bytes(png(img))

    ico = [16, 24, 32, 48, 64, 128, 256]
    images[256].save(OUT / "grit.ico", sizes=[(p, p) for p in ico], bitmap_format="bmp",
                     append_images=[images[p] for p in ico[:-1]])

    # ICNS is a header plus tagged PNGs; written by hand so nothing is resampled
    types = [(b"icp4", 16), (b"icp5", 32), (b"icp6", 64), (b"ic07", 128), (b"ic08", 256),
             (b"ic09", 512), (b"ic10", 1024), (b"ic11", 32), (b"ic12", 64), (b"ic13", 256), (b"ic14", 512)]
    body = b""
    for tag, px in types:
        data = png(images[px])
        body += tag + struct.pack(">I", len(data) + 8) + data
    (OUT / "grit.icns").write_bytes(b"icns" + struct.pack(">I", len(body) + 8) + body)


if __name__ == "__main__":
    main()
