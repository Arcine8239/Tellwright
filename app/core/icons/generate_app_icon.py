"""Tellwright's app icon (window, taskbar, installer), drawn from brand/*.svg by brand.py.

Up to 24 px the small drawing, from 32 px the full one. Run: `python -I app/core/icons/generate_app_icon.py` (Pillow only).
"""

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from brand import icon  # noqa: E402


def main():
    outputs = {"32x32.png": 32, "64x64.png": 64, "128x128.png": 128, "128x128@2x.png": 256, "icon.png": 512}
    for name, size in outputs.items():
        icon(size).save(os.path.join(HERE, name), optimize=True)
    ico_sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    icon(256).save(
        os.path.join(HERE, "icon.ico"),
        sizes=[(s, s) for s in ico_sizes],
        append_images=[icon(s) for s in ico_sizes],
    )
    print("app icons written to", HERE)


if __name__ == "__main__":
    main()
