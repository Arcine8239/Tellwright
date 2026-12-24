"""Draws the Tellwright brand SVGs (brand/*.svg) with Pillow: rect, path and circle are all they use."""

import os
import re
import xml.etree.ElementTree as ET

from PIL import Image, ImageDraw

HERE = os.path.dirname(os.path.abspath(__file__))
SUPER = 16  # supersampling for clean edges


def _points(d, steps=32):
    """A path's subpaths as point lists. Commands: M m L l H h V v C c S s Z z."""
    tokens = re.findall(r"[A-Za-z]|-?(?:\d*\.\d+|\d+)", d)
    paths, path, at, start, last, cmd, i = [], [], (0.0, 0.0), (0.0, 0.0), None, "", 0

    def take(n):
        nonlocal i
        values = [float(t) for t in tokens[i : i + n]]
        i += n
        return values

    def pair(values, k, rel):
        return (values[k] + (at[0] if rel else 0), values[k + 1] + (at[1] if rel else 0))

    while i < len(tokens):
        if tokens[i].isalpha():
            cmd = tokens[i]
            i += 1
        rel, op = cmd.islower(), cmd.upper()
        if op == "Z":
            path.append(start)
            at, last = start, None
            continue
        if op == "M":
            if path:
                paths.append(path)
            at = start = pair(take(2), 0, rel)
            path, last = [at], None
            cmd = "l" if rel else "L"
        elif op in "LHV":
            if op == "L":
                to = pair(take(2), 0, rel)
            else:
                (v,) = take(1)
                to = (v + (at[0] if rel else 0), at[1]) if op == "H" else (at[0], v + (at[1] if rel else 0))
            path.append(to)
            at, last = to, None
        elif op in "CS":
            if op == "C":
                v = take(6)
                c1, c2, end = pair(v, 0, rel), pair(v, 2, rel), pair(v, 4, rel)
            else:
                v = take(4)
                c1 = (2 * at[0] - last[0], 2 * at[1] - last[1]) if last else at
                c2, end = pair(v, 0, rel), pair(v, 2, rel)
            for n in range(1, steps + 1):
                t = n / steps
                u = 1 - t
                path.append(
                    tuple(u**3 * at[k] + 3 * u * u * t * c1[k] + 3 * u * t * t * c2[k] + t**3 * end[k] for k in (0, 1))
                )
            at, last = end, c2
        else:
            raise ValueError(f"path command {cmd!r}")
    paths.append(path)
    return paths


def draw(name, size, swap=None):
    """brand/<name>.svg at size x size. `swap` recolours: {"#ffc21a": "#9a968a"}."""
    swap = swap or {}
    colour = lambda v: None if v in (None, "none") else swap.get(v, v)
    s = size * SUPER / 100
    img = Image.new("RGBA", (size * SUPER, size * SUPER), (0, 0, 0, 0))
    pen = ImageDraw.Draw(img)
    for el in ET.parse(os.path.join(HERE, "brand", name + ".svg")).getroot():
        tag = el.tag.rsplit("}", 1)[-1]
        fill, stroke = colour(el.get("fill")), colour(el.get("stroke"))
        width = float(el.get("stroke-width", 0)) * s
        if tag == "rect":
            pen.rounded_rectangle([0, 0, size * SUPER - 1, size * SUPER - 1], radius=float(el.get("rx", 0)) * s, fill=fill)
        elif tag == "circle":
            x, y, r = (float(el.get(k)) * s for k in ("cx", "cy", "r"))
            pen.ellipse([x - r, y - r, x + r, y + r], fill=fill)
        elif tag == "path":
            for points in _points(el.get("d")):
                scaled = [(x * s, y * s) for x, y in points]
                if fill:
                    pen.polygon(scaled, fill=fill)
                if stroke:
                    pen.line(scaled, fill=stroke, width=round(width), joint="curve")
                    for x, y in (scaled[0], scaled[-1]):  # round caps
                        pen.ellipse([x - width / 2, y - width / 2, x + width / 2, y + width / 2], fill=stroke)
        else:
            raise ValueError(f"element {tag!r}")
    return img


def icon(size, swap=None):
    """The app icon at one size: the small drawing up to 24 px, the full one from 32 up."""
    name = "tellwright-icon-small" if size <= 24 else "tellwright-icon"
    return draw(name, size, swap).resize((size, size), Image.LANCZOS)
