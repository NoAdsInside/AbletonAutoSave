#!/usr/bin/env python3
"""Generate the app and tray icons for crates/app/icons.

Requires Pillow (pip install pillow). Run from the repository root:
    python3 scripts/gen-icons.py

The design is original: a rounded square with a circular "restore" arrow around a dot.
"""

from pathlib import Path

from PIL import Image, ImageDraw

OUT = Path(__file__).resolve().parent.parent / "crates" / "app" / "icons"
SS = 4  # supersampling factor for smooth edges

BG_TOP = (17, 94, 89)      # teal
BG_BOTTOM = (13, 60, 66)
FG = (240, 253, 250)


def arrow(draw: ImageDraw.ImageDraw, size: int, color, width_ratio: float) -> None:
    """Circular arrow (about 300 degrees) with an arrowhead, plus a centre dot."""
    c = size / 2
    r = size * 0.30
    w = max(1, int(size * width_ratio))
    box = [c - r, c - r, c + r, c + r]
    draw.arc(box, start=-60, end=210, fill=color, width=w)
    # Arrowhead at the arc's start (angle -60 degrees), pointing clockwise.
    import math
    a = math.radians(-60)
    tip_x, tip_y = c + r * math.cos(a), c + r * math.sin(a)
    head = size * 0.13
    draw.polygon(
        [
            (tip_x + head * 0.9, tip_y - head * 0.15),
            (tip_x - head * 0.55, tip_y - head * 0.75),
            (tip_x - head * 0.25, tip_y + head * 0.75),
        ],
        fill=color,
    )
    dot = size * 0.075
    draw.ellipse([c - dot, c - dot, c + dot, c + dot], fill=color)


def app_icon(size: int) -> Image.Image:
    big = size * SS
    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    # Vertical gradient background in a rounded square (macOS-style margins).
    grad = Image.new("RGBA", (big, big))
    gd = ImageDraw.Draw(grad)
    for y in range(big):
        t = y / (big - 1)
        col = tuple(int(BG_TOP[i] + (BG_BOTTOM[i] - BG_TOP[i]) * t) for i in range(3)) + (255,)
        gd.line([(0, y), (big, y)], fill=col)
    mask = Image.new("L", (big, big), 0)
    margin = int(big * 0.09)
    ImageDraw.Draw(mask).rounded_rectangle(
        [margin, margin, big - margin, big - margin], radius=int(big * 0.2), fill=255
    )
    img.paste(grad, (0, 0), mask)
    arrow(ImageDraw.Draw(img), big, FG + (255,), 0.075)
    return img.resize((size, size), Image.LANCZOS)


def tray_template(size: int) -> Image.Image:
    """Black glyph on transparent: macOS tints template images for light/dark menu bars."""
    big = size * SS
    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    arrow(ImageDraw.Draw(img), big, (0, 0, 0, 255), 0.11)
    return img.resize((size, size), Image.LANCZOS)


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    master = app_icon(1024)
    for name, size in [("32x32.png", 32), ("128x128.png", 128), ("128x128@2x.png", 256), ("icon.png", 512)]:
        (master if size == 1024 else app_icon(size)).save(OUT / name)
    master.save(OUT / "icon.icns", sizes=[(16, 16), (32, 32), (64, 64), (128, 128), (256, 256), (512, 512), (1024, 1024)])
    app_icon(256).save(OUT / "icon.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (256, 256)])
    tray_template(44).save(OUT / "tray-template.png")  # 22 pt @2x
    print(f"icons written to {OUT}")


if __name__ == "__main__":
    main()
