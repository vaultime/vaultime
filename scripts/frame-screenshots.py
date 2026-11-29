# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

"""Rounds the corners of screenshots like a window and saves each as WebP
beside the PNG, which goes.

    python scripts/frame-screenshots.py <radius-px> <file.png> [file.png ...]

Needs Pillow.
"""

import sys
from pathlib import Path

from PIL import Image, ImageDraw

# The mask is drawn this many times larger and scaled down, for a smooth edge.
SUPERSAMPLE = 4
# Keeps text crisp at a tenth of the PNG's size.
WEBP_QUALITY = 90


def frame(path, radius):
    image = Image.open(path).convert("RGBA")
    width, height = image.size
    mask = Image.new("L", (width * SUPERSAMPLE, height * SUPERSAMPLE), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        (0, 0, width * SUPERSAMPLE - 1, height * SUPERSAMPLE - 1),
        radius * SUPERSAMPLE,
        fill=255,
    )
    image.putalpha(mask.resize((width, height), Image.Resampling.LANCZOS))
    out = path.with_suffix(".webp")
    image.save(out, "WEBP", quality=WEBP_QUALITY, method=6, alpha_quality=100)
    path.unlink()
    return out


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    for file in sys.argv[2:]:
        print(frame(Path(file), round(float(sys.argv[1]))))
