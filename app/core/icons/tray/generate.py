"""Tellwright's tray icons: the Tellwright tile (brand/tellwright-icon-small.svg) in every state.

Same shape always. Work mode off (paused) is a grey tile, loading is half yellow, on is yellow.
A recording adds a red dot; the other marks sit in the same corner. Both taskbar themes; only the
grey differs. Run: `python -I app/core/icons/tray/generate.py` (Pillow only).
"""

import base64
import io
import os
import sys

from PIL import Image, ImageDraw

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
from brand import SUPER, draw  # noqa: E402

SIZES = (16, 20, 24, 32)  # Windows tray at 100, 125, 150 and 200 % scaling
FILLS = ("off", "loading", "on")
MARKS = ("none", "listening", "drafting", "meeting", "agent", "error")
GREY = {"dark": "#b5b1a6", "light": "#8d897c"}  # by the taskbar's theme
RED, BLUE, ORANGE, INK, PAPER = "#e5372b", "#1f46d8", "#ec4a1c", "#16161a", "#fffefa"


def mark_on(img, mark):
    """The state's mark in the lower right, with a clear gap around it."""
    S = img.width
    k = S / 100
    if mark == "none":
        return img
    cx, cy, r = 77 * k, 77 * k, 21 * k
    pen = ImageDraw.Draw(img)
    pen.ellipse([cx - r - 6 * k, cy - r - 6 * k, cx + r + 6 * k, cy + r + 6 * k], fill=(0, 0, 0, 0))
    disc = {"listening": RED, "meeting": RED, "agent": BLUE, "error": ORANGE, "drafting": PAPER}[mark]
    pen.ellipse([cx - r, cy - r, cx + r, cy + r], fill=disc)
    if mark == "meeting":
        pen.ellipse([cx - r * 0.4, cy - r * 0.4, cx + r * 0.4, cy + r * 0.4], fill=PAPER)
    elif mark == "drafting":
        for dx in (-0.55, 0, 0.55):
            x = cx + dx * r
            pen.ellipse([x - r * 0.2, cy - r * 0.2, x + r * 0.2, cy + r * 0.2], fill=INK)
    elif mark == "error":
        pen.rectangle([cx - r * 0.14, cy - r * 0.58, cx + r * 0.14, cy + r * 0.12], fill=PAPER)
        pen.ellipse([cx - r * 0.17, cy + r * 0.3, cx + r * 0.17, cy + r * 0.64], fill=PAPER)
    return img


def render(fill, mark, theme, size):
    name = "tellwright-icon-small"
    img = draw(name, size) if fill == "on" else draw(name, size, {"#ffc21a": GREY[theme]})
    if fill == "loading":
        low = (0, img.height // 2)
        img.paste(draw(name, size).crop((*low, img.width, img.height)), low)
    return mark_on(img, mark).resize((size, size), Image.LANCZOS)


def svg(fill, mark, theme):
    """The 32 px drawing wrapped in a 24-unit SVG, so the two can never differ."""
    data = io.BytesIO()
    render(fill, mark, theme, 96).save(data, "PNG", optimize=True)
    uri = "data:image/png;base64," + base64.b64encode(data.getvalue()).decode()
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">'
        f'<image width="24" height="24" href="{uri}"/></svg>\n'
    )


def main():
    for theme in GREY:
        for sub in ("svg", "png", "ico"):
            os.makedirs(os.path.join(HERE, theme, sub), exist_ok=True)
        for fill in FILLS:
            for mark in MARKS:
                name = f"{fill}-{mark}"
                with open(os.path.join(HERE, theme, "svg", name + ".svg"), "w", newline="\n") as f:
                    f.write(svg(fill, mark, theme))
                imgs = [render(fill, mark, theme, s) for s in SIZES]
                for s, im in zip(SIZES, imgs):
                    im.save(os.path.join(HERE, theme, "png", f"{name}-{s}.png"), optimize=True)
                big = render(fill, mark, theme, 32)
                big.save(
                    os.path.join(HERE, theme, "ico", name + ".ico"),
                    sizes=[(s, s) for s in SIZES],
                    append_images=imgs,
                )
    print("tray icons written to", HERE)


if __name__ == "__main__":
    main()
