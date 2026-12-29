"""Draws the app's icon at every size the app's platforms want.

A batey is the open plaza in the middle of a Taíno village, edged with stones, where people meet. The icon is one from above:
the lit plaza, its stones, and the bohíos around it with their doors to the middle; together they make a sun. Where it is
small, the stones and doors are left out. A platform the app has no folder for is left out.

    python tool/icons.py        # needs Pillow
"""

from __future__ import annotations

import math
from pathlib import Path

from PIL import Image, ImageDraw

APP = Path(__file__).resolve().parent.parent

# The accent and the warning colour of lib/src/look.dart, with a lighter and a darker one of each.
CYAN, CYAN_DARK = "#22B8CF", "#14798A"
WARM, WARM_LIGHT = "#D97757", "#F0A184"
LIGHT = "#FFD9A0"
TILE_TOP, TILE_FOOT = "#182127", "#0A0D0F"

SIDE = 512  # what the shapes are measured in
MIDDLE = SIDE / 2
CORNER = 115
BOHIOS = 6
STONES = 18
GLOW = 236
SMALL = 48  # below this many pixels the plain drawing is used

# Android shows no more of an adaptive icon for certain than a circle of 66 of its 108 units.
ADAPTIVE = 0.68

Point = tuple[float, float]


def _curve(a: Point, b: Point, c: Point, steps: int = 24) -> list[Point]:
    """The quadratic curve from `a` to `c` that `b` pulls."""
    return [
        tuple((1 - t) ** 2 * p + 2 * t * (1 - t) * q + t * t * r for p, q, r in zip(a, b, c))
        for t in (i / steps for i in range(steps + 1))
    ]


def _grown(points: list[Point], by: float) -> list[Point]:
    """`points`, a shape that bulges everywhere, with its edge moved out by `by` and its corners rounded."""
    around = [(x + by * math.cos(a), y + by * math.sin(a))
              for x, y in points for a in (math.tau * i / 16 for i in range(16))]
    # The convex hull, by Andrew's monotone chain.
    around = sorted(set(around))

    def half(points: list[Point]) -> list[Point]:
        hull: list[Point] = []
        for x, y in points:
            while len(hull) > 1 and (
                (hull[-1][0] - hull[-2][0]) * (y - hull[-2][1])
                <= (hull[-1][1] - hull[-2][1]) * (x - hull[-2][0])
            ):
                hull.pop()
            hull.append((x, y))
        return hull[:-1]

    return half(around) + half(around[::-1])


def _turned(points: list[Point], degrees: float) -> list[Point]:
    c, s = math.cos(math.radians(degrees)), math.sin(math.radians(degrees))
    return [(MIDDLE + (x - MIDDLE) * c - (y - MIDDLE) * s, MIDDLE + (x - MIDDLE) * s + (y - MIDDLE) * c)
            for x, y in points]


def _mixed(a: str, b: str, part: float) -> str:
    """`part` of the colour `b` over `a`."""
    pairs = ((int(a[i:i + 2], 16), int(b[i:i + 2], 16)) for i in (1, 3, 5))
    return "#" + "".join(f"{round(p + (q - p) * part):02X}" for p, q in pairs)


def _bohio() -> list[tuple[str, list[Point]]]:
    """The one above the plaza, its door down."""
    wide, foot = 54, 135

    def at(x: float, y: float) -> Point:
        return MIDDLE + x * wide, foot + y * wide

    eaves = _curve(at(1, -.70), at(0, -.44), at(-1, -.70))
    shade = _mixed(CYAN, CYAN_DARK, .45)
    band = _curve(at(-.55, -1.18), at(0, -1.0), at(.55, -1.18))
    line = [(x, y - 2) for x, y in band] + [(x, y + 2) for x, y in reversed(band)]
    return [
        (CYAN_DARK, [at(-.68, -.75), *_curve(at(-.68, -.06), at(0, .12), at(.68, -.06)), at(.68, -.75)]),
        (LIGHT, [at(-.24, .03), *_curve(at(-.24, -.42), at(0, -.66), at(.24, -.42)), at(.24, .03)]),
        (CYAN, _grown([at(0, -1.95), *eaves], 2)),
        (shade, [at(0, -1.95), *_curve(at(1, -.70), at(.66, -.60), at(.34, -.58))]),
        (CYAN_DARK, line),
    ]


def shapes(plain: bool) -> list[tuple[str, list[Point]]]:
    """All but the tile and the plaza, from the lowest to the topmost."""
    found = []
    if plain:
        roof = _grown([(MIDDLE, 34), *_curve((314, 122), (MIDDLE, 146), (198, 122))], 6)
        parts = [(CYAN, roof)]
    else:
        parts = _bohio()
        for i in range(STONES):
            # No two of them are of one height.
            long = 19 + 3 * math.sin(i * 2.1)
            stone = _grown([(254, 159), (258, 159), (254, 147 + long), (258, 147 + long)], 6)
            found.append((LIGHT, _turned(stone, 360 * i / STONES + 10)))
    for i in range(BOHIOS):
        found += [(colour, _turned(points, 360 * i / BOHIOS)) for colour, points in parts]
    return found


def plaza(plain: bool) -> float:
    return 92 if plain else 78


def _spread(side: int, radius: float) -> Image.Image:
    """255 in the middle, 0 from `radius` pixels on."""
    out = Image.new("L", (side, side), 0)
    pen, middle = ImageDraw.Draw(out), side / 2
    for value in range(1, 256):
        r = radius * (1 - value / 256)
        pen.ellipse((middle - r, middle - r, middle + r, middle + r), fill=value)
    return out


def draw(size: int, *, tile: bool = True, plain: bool | None = None, scale: float = 1.0,
         only: str | None = None) -> Image.Image:
    """The icon at `size` pixels: with its tile or on nothing, `scale` of its size, all in the colour `only`."""
    plain = size < SMALL if plain is None else plain
    side = size * max(4, math.ceil(256 / size))
    unit = side / SIDE

    def place(points: list[Point]) -> list[Point]:
        return [((MIDDLE + (x - MIDDLE) * scale) * unit, (MIDDLE + (y - MIDDLE) * scale) * unit)
                for x, y in points]

    image = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    if tile:
        ground = Image.composite(Image.new("RGB", (side, side), TILE_FOOT), Image.new("RGB", (side, side), TILE_TOP),
                                 Image.linear_gradient("L").resize((side, side)))
        glow = _spread(side, GLOW * unit).point(lambda v: v // 2)
        ground.paste(Image.new("RGB", (side, side), WARM), (0, 0), glow)
        mask = Image.new("L", (side, side), 0)
        ImageDraw.Draw(mask).rounded_rectangle((0, 0, side - 1, side - 1), CORNER * unit, fill=255)
        image.paste(ground, (0, 0), mask)

    radius = plaza(plain) * scale * unit
    mask = Image.new("L", (side, side), 0)
    ImageDraw.Draw(mask).ellipse((side / 2 - radius, side / 2 - radius, side / 2 + radius, side / 2 + radius), fill=255)
    lit = Image.new("RGB", (side, side), only or WARM)
    if not only:
        lit.paste(Image.new("RGB", (side, side), WARM_LIGHT), (0, 0), _spread(side, radius))
    image.paste(lit, (0, 0), mask)

    pen = ImageDraw.Draw(image)
    for colour, points in shapes(plain):
        pen.polygon(place(points), fill=only or colour)
    return image.resize((size, size), Image.LANCZOS)


def svg(plain: bool) -> str:
    drawn = "".join(
        f'  <path fill="{colour}" d="M{" ".join(f"{x:.1f} {y:.1f}" for x, y in points)}Z"/>\n'
        for colour, points in shapes(plain)
    )
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {SIDE} {SIDE}" width="{SIDE}" height="{SIDE}">
  <title>Bohío</title>
  <!-- Written by tool/icons.py: change the drawing there. -->
  <defs>
    <linearGradient id="tile" x2="0" y2="1"><stop stop-color="{TILE_TOP}"/><stop offset="1" stop-color="{TILE_FOOT}"/></linearGradient>
    <radialGradient id="plaza"><stop stop-color="{WARM_LIGHT}"/><stop offset="1" stop-color="{WARM}"/></radialGradient>
    <radialGradient id="glow"><stop stop-color="{WARM}" stop-opacity=".5"/><stop offset="1" stop-color="{WARM}" stop-opacity="0"/></radialGradient>
  </defs>
  <rect width="{SIDE}" height="{SIDE}" rx="{CORNER}" fill="url(#tile)"/>
  <circle cx="{MIDDLE:.0f}" cy="{MIDDLE:.0f}" r="{GLOW}" fill="url(#glow)"/>
  <circle cx="{MIDDLE:.0f}" cy="{MIDDLE:.0f}" r="{plaza(plain)}" fill="url(#plaza)"/>
{drawn}</svg>
"""


ANDROID_ICON = """<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background"/>
    <foreground android:drawable="@mipmap/ic_launcher_foreground"/>
    <monochrome android:drawable="@mipmap/ic_launcher_monochrome"/>
</adaptive-icon>
"""

ANDROID_GROUND = f"""<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="ic_launcher_background">{TILE_TOP}</color>
</resources>
"""


def _write(file: Path, text: str) -> None:
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_text(text, encoding="utf-8", newline="")


def _save(file: Path, image: Image.Image, **how: object) -> None:
    file.parent.mkdir(parents=True, exist_ok=True)
    image.save(file, **how)


def main() -> None:
    icon = APP / "assets" / "icon"
    _save(icon / "bohio-app_icon_1024.png", draw(1024))
    # What the app shows of itself.
    _save(icon / "bohio-app_mark.png", draw(224))
    _write(icon / "bohio-app.svg", svg(plain=False))
    _write(icon / "bohio-app_small.svg", svg(plain=True))

    if (APP / "windows").is_dir():
        sizes = (16, 20, 24, 32, 40, 48, 64, 256)
        _save(APP / "windows" / "runner" / "resources" / "app_icon.ico", draw(256),
              sizes=[(n, n) for n in sizes], append_images=[draw(n) for n in sizes[:-1]])

    if (APP / "linux").is_dir():
        _save(APP / "linux" / "runner" / "resources" / "bohio-app.png", draw(256))

    if (APP / "android").is_dir():
        res = APP / "android" / "app" / "src" / "main" / "res"
        for name, n in (("mdpi", 48), ("hdpi", 72), ("xhdpi", 96), ("xxhdpi", 144), ("xxxhdpi", 192)):
            folder, layer = res / f"mipmap-{name}", n * 108 // 48
            _save(folder / "ic_launcher.png", draw(n))
            _save(folder / "ic_launcher_foreground.png", draw(layer, tile=False, plain=False, scale=ADAPTIVE))
            _save(folder / "ic_launcher_monochrome.png",
                  draw(layer, tile=False, plain=True, scale=ADAPTIVE, only="#FFFFFF"))
        _write(res / "mipmap-anydpi-v26" / "ic_launcher.xml", ANDROID_ICON)
        _write(res / "values" / "ic_launcher_background.xml", ANDROID_GROUND)

    if (APP / "macos").is_dir():
        for n in (16, 32, 64, 128, 256, 512, 1024):
            _save(APP / "macos" / "Runner" / "Assets.xcassets" / "AppIcon.appiconset" / f"app_icon_{n}.png", draw(n))


if __name__ == "__main__":
    main()
