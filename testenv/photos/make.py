#!/usr/bin/env python3
"""Draws the station photos of the waterdata samples: a river with a staff
gauge, the water as high as the station's warning level, in the river's
colour. Writes <code>.png next to this file; the samples carry them as hex."""

import os
from PIL import Image, ImageDraw

W, H = 120, 80
WATER = {
    "Duna": (52, 101, 164),
    "Tisza": (44, 120, 130),
    "Dráva": (40, 140, 150),
    "Rába": (70, 125, 95),
    "Maros": (125, 105, 80),
    "Szamos": (95, 110, 125),
    "Körös": (110, 115, 70),
    "Zagyva": (120, 95, 70),
}
# code, river, warning level in cm, sun's place.
STATIONS = [
    ("DU001", "Duna", 650, 20),
    ("DU002", "Duna", 700, 95),
    ("DU003", "Duna", 600, 60),
    ("DU004", "Duna", 650, 30),
    ("TI001", "Tisza", 700, 85),
    ("TI002", "Tisza", 650, 25),
    ("TI003", "Tisza", 600, 70),
    ("DR001", "Dráva", 350, 40),
    ("RA001", "Rába", 300, 90),
    ("MA001", "Maros", 400, 15),
    ("SZ001", "Szamos", 450, 55),
    ("KO001", "Körös", 500, 100),
]


def draw(river: str, level: int, sun: int) -> Image.Image:
    image = Image.new("RGB", (W, H), (176, 214, 240))
    d = ImageDraw.Draw(image)
    d.rectangle((0, 0, W, 14), fill=(150, 196, 232))
    d.ellipse((sun - 7, 6, sun + 7, 20), fill=(250, 214, 92))
    # The far bank, and the water below it.
    d.polygon([(0, 38), (30, 32), (70, 36), (W, 30), (W, 44), (0, 44)], fill=(96, 150, 72))
    water_top = 44
    d.rectangle((0, water_top, W, H), fill=WATER[river])
    for y in range(water_top + 6, H, 7):
        for x in range((y * 7) % 13, W, 22):
            d.line((x, y, x + 8, y), fill=tuple(min(255, c + 45) for c in WATER[river]))
    # The staff gauge: a white board with red marks, in the water to its level.
    x0, x1, top = 84, 92, 18
    d.rectangle((x0, top, x1, H - 4), fill=(245, 245, 245), outline=(60, 60, 60))
    for y in range(top + 3, H - 4, 6):
        d.line((x0 + 1, y, x1 - 3, y), fill=(200, 40, 40))
    surface = water_top + 10 - level // 50
    d.rectangle((x0 + 1, surface, x1 - 1, H - 5), fill=WATER[river])
    d.line((x0 - 6, surface, x1 + 6, surface), fill=(30, 50, 90))
    return image.quantize(colors=16)


here = os.path.dirname(os.path.abspath(__file__))
for code, river, level, sun in STATIONS:
    path = os.path.join(here, f"{code}.png")
    draw(river, level, sun).save(path, optimize=True)
    print(code, os.path.getsize(path))
