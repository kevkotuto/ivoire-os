"""Generate single-play 192px utility APNGs. The ZIP archive icon has its own animator."""

from collections import deque
from concurrent.futures import ProcessPoolExecutor
from math import atan2, cos, pi, radians, sin
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[1] / "docs/design/icones/systeme"
SIZE = (192, 192)
CLEAR = (0, 0, 0, 0)
INK = "#202b58"
PAPER = "#fff0d2"
AZURE = "#5685ed"
MINT = "#6be5bf"


def pose(im, *, dx=0, dy=0, angle=0, sx=1, sy=1, pivot=(96, 96)):
    """Affine transform of an isolated component, around its actual hinge."""
    x, y = pivot
    c, s = cos(radians(angle)), sin(radians(angle))
    a, b, d, e = c / sx, s / sx, -s / sy, c / sy
    matrix = (
        a,
        b,
        x - a * (x + dx) - b * (y + dy),
        d,
        e,
        y - d * (x + dx) - e * (y + dy),
    )
    return im.transform(SIZE, Image.Transform.AFFINE, matrix, Image.Resampling.BICUBIC)


def green(r, g, b):
    return g > r and g > b


def blue(r, g, b):
    return b > r + 10 and b > g


def gold(r, g, b):
    return r > b + 35 and r > g


def red(r, g, b):
    return r > g + 40 and r > b + 30


# detail selector, concealed backing colour, travel/rotation/scaling at full amplitude, hinge
PARTS = {
    "download": (
        lambda x, y, r, g, b: green(r, g, b),
        CLEAR,
        (0, 9, 0, 1, 1),
        (96, 90),
    ),
    "backup": (
        lambda x, y, r, g, b: green(r, g, b) and y < 115,
        "#949de7",
        (0, -11, 0, 1, 1),
        (96, 90),
    ),
    "installer": (
        lambda x, y, r, g, b: green(r, g, b),
        "#bf7d0e",
        (0, 10, 0, 1, 1),
        (96, 80),
    ),
    "eject": (lambda x, y, r, g, b: y < 129, CLEAR, (0, -12, 0, 1, 1), (96, 90)),
    "wifi": (
        lambda x, y, r, g, b: green(r, g, b),
        CLEAR,
        (0, -4, 0, 1.09, 1.03),
        (96, 125),
    ),
    "hotspot": (
        lambda x, y, r, g, b: green(r, g, b),
        CLEAR,
        (0, -3, 0, 1.10, 1.04),
        (96, 125),
    ),
    "speaker": (
        lambda x, y, r, g, b: gold(r, g, b),
        CLEAR,
        (7, 0, 0, 1.08, 1),
        (120, 96),
    ),
    "projector": (
        lambda x, y, r, g, b: gold(r, g, b) and y < 86,
        CLEAR,
        (0, -8, 0, 1.1, 1.05),
        (96, 83),
    ),
    "printer": (
        lambda x, y, r, g, b: y >= 114 and 54 <= x <= 137,
        "#252c55",
        (0, 12, 0, 1, 1),
        (96, 126),
    ),
    "lock": (
        lambda x, y, r, g, b: y < 92 and blue(r, g, b),
        CLEAR,
        (0, 0, -17, 0.87, 1),
        (56, 79),
    ),
    "notifications": (
        lambda x, y, r, g, b: blue(r, g, b) and y > 130,
        CLEAR,
        (1, -1, 26, 1, 1),
        (96, 126),
    ),
    "move": (
        lambda x, y, r, g, b: blue(r, g, b),
        "#ffbd30",
        (14, 0, 0, 0.94, 1),
        (110, 109),
    ),
    "usb": (lambda x, y, r, g, b: y < 63, CLEAR, (0, 13, 0, 1, 1), (96, 65)),
    "accessibility": (
        lambda x, y, r, g, b: y < 68 and 69 < x < 122,
        CLEAR,
        (0, -4, 0, 1, 1),
        (96, 60),
    ),
    "user": (lambda x, y, r, g, b: y < 101, CLEAR, (0, 6, -8, 1, 0.96), (96, 92)),
    "accounts": (
        lambda x, y, r, g, b: blue(r, g, b),
        CLEAR,
        (0, -6, 0, 1.06, 1.04),
        (96, 146),
    ),
    "mute": (
        lambda x, y, r, g, b: red(r, g, b),
        CLEAR,
        (0, 0, 12, 0.65, 0.65),
        (146, 99),
    ),
    "audio": (
        lambda x, y, r, g, b: blue(r, g, b),
        "#fb706a",
        (0, -7, -10, 1, 1),
        (96, 93),
    ),
    "mouse": (
        lambda x, y, r, g, b: blue(r, g, b),
        "#a1e7d9",
        (0, 8, 0, 1, 1),
        (96, 75),
    ),
    "microphone": (
        lambda x, y, r, g, b: (
            red(r, g, b) or (60 <= x <= 130 and y < 127 and blue(r, g, b))
        ),
        CLEAR,
        (0, 5, 0, 0.93, 0.96),
        (96, 118),
    ),
    "brightness": (
        lambda x, y, r, g, b: (x - 96) ** 2 + (y - 96) ** 2 > 44**2,
        CLEAR,
        (0, 0, 34, 1, 1),
        (96, 96),
    ),
    "language": (
        lambda x, y, r, g, b: (
            (r > b and r > g) or (x > 96 and y > 95 and r < 70 and g < 70)
        ),
        "#85b3ee",
        (4, -5, 0, 1.10, 1.10),
        (117, 118),
    ),
    "vpn": (
        lambda x, y, r, g, b: green(r, g, b) and x > 104 and y > 104 and g > 155,
        "#253c99",
        (0, 0, 0, 0.62, 0.62),
        (131, 130),
    ),
    "shield": (
        lambda x, y, r, g, b: green(r, g, b),
        "#253c99",
        (0, 0, -5, 0.77, 0.77),
        (104, 105),
    ),
    "picture": (
        lambda x, y, r, g, b: gold(r, g, b),
        "#76c9ed",
        (12, -7, 0, 0.91, 0.91),
        (132, 64),
    ),
    "notes": (
        lambda x, y, r, g, b: gold(r, g, b) and y > 94 and r > g + 35,
        "#f4dfbb",
        (0, 0, 0, 0.52, 1),
        (53, 119),
    ),
    "text": (
        lambda x, y, r, g, b: blue(r, g, b) and y > 86,
        "#f3e4cf",
        (0, 0, 0, 0.47, 1),
        (47, 114),
    ),
    "recovery": (
        lambda x, y, r, g, b: blue(r, g, b) and (x - 96) ** 2 + (y - 96) ** 2 < 39**2,
        "#f8ecda",
        (0, 0, -66, 1, 1),
        (96, 96),
    ),
    "screenshot": (
        lambda x, y, r, g, b: green(r, g, b),
        CLEAR,
        (0, 0, 0, 0.85, 0.85),
        (96, 96),
    ),
    "code": (
        lambda x, y, r, g, b: blue(r, g, b) and y > 81,
        "#f5e6d0",
        (0, 0, 0, 1.15, 1),
        (96, 116),
    ),
}


# When a mark overlaps the outer silhouette, refill only pixels with artwork on both sides.
# This keeps transparent space around the moving detail instead of leaving an opaque ghost.
def split(im, spec):
    select, backing, motion, hinge = spec
    fixed, detail = im.copy(), Image.new("RGBA", SIZE)
    for y in range(192):
        for x in range(192):
            r, g, b, a = im.getpixel((x, y))
            if a and select(x, y, r, g, b):
                detail.putpixel((x, y), (r, g, b, a))
                fixed.putpixel((x, y), CLEAR)
    if backing != CLEAR:
        # Reconstruct the surface hidden by the detail from its immediate neighbours.
        # Dilate by two pixels so the original antialiased colour edge does not leave a halo.
        mask = (
            detail.getchannel("A")
            .point(lambda a: 255 if a > 95 else 0)
            .filter(ImageFilter.MaxFilter(5))
        )
        bounds = mask.getbbox()
        marked = bytearray(mask.tobytes())
        neighbours = ((-1, 0), (1, 0), (0, -1), (0, 1))
        queue = deque()
        for y in range(bounds[1], bounds[3]):
            for x in range(bounds[0], bounds[2]):
                idx = 192 * y + x
                if marked[idx] and any(
                    not marked[192 * (y + dy) + x + dx] for dx, dy in neighbours
                ):
                    queue.append((x, y))
                    marked[idx] = 128
        while queue:
            x, y = queue.popleft()
            for dx, dy in neighbours:
                xx, yy = x + dx, y + dy
                idx = 192 * yy + xx
                if not marked[idx]:
                    fixed.putpixel((x, y), fixed.getpixel((xx, yy)))
                    break
            marked[192 * y + x] = 0
            for dx, dy in neighbours:
                xx, yy = x + dx, y + dy
                idx = 192 * yy + xx
                if marked[idx] == 255:
                    marked[idx] = 128
                    queue.append((xx, yy))
        fixed.putalpha(ImageChops.darker(fixed.getchannel("A"), im.getchannel("A")))
    return fixed, detail, motion, hinge


def hinged_cut(im, w):
    # Each continuous blade is attached to the opposite handle across the central rivet.
    pivot = (96, 95)
    left, right = Image.new("RGBA", SIZE), Image.new("RGBA", SIZE)
    for y in range(192):
        for x in range(192):
            if im.getpixel((x, y))[3]:
                (left if (x < 96) == (y < 95) else right).putpixel(
                    (x, y), im.getpixel((x, y))
                )
    out = Image.alpha_composite(
        pose(left, angle=29 * w, pivot=pivot), pose(right, angle=-29 * w, pivot=pivot)
    )
    d = ImageDraw.Draw(out)
    d.ellipse((86, 83, 106, 103), fill="#ff7469")
    d.ellipse((90, 87, 102, 99), fill="#ff9286")
    return out


def mail_flap(im, w):
    # A ruled letter becomes visible behind the folding envelope flap.
    out = im.copy()
    d = ImageDraw.Draw(out)
    d.rounded_rectangle((20, 38, 171, 153), radius=15, fill="#d48d19")
    top = round(58 - 32 * w)
    d.rounded_rectangle((34, top, 157, 139), radius=5, fill=PAPER)
    for yy in (top + 14, top + 23):
        d.rounded_rectangle((47, yy, 123, yy + 3), radius=1, fill="#97a1c3")
    d.polygon(
        [(20, 48), (96, 111), (171, 48), (171, 138), (162, 152), (30, 152), (20, 138)],
        fill="#ec9c12",
    )
    d.polygon(
        [(23, 144), (92, 94), (100, 94), (169, 144), (161, 152), (31, 152)],
        fill="#ffb733",
    )
    tip = round(111 - 80 * w)
    d.polygon([(24, 44), (167, 44), (96, tip)], fill="#ffcf74")
    # The front pocket and its corners are stationary and occlude the rising letter.
    pocket = Image.new("L", SIZE)
    ImageDraw.Draw(pocket).polygon(
        [(19, 47), (89, 108), (97, 111), (105, 107), (173, 47), (175, 157), (17, 157)],
        fill=255,
    )
    out.paste(im, mask=pocket)
    return Image.blend(im, out, min(1, w * 4))


def trace_map(im):
    # Phase map follows the existing circular arrow even across transparency.
    return [
        (x, y, (atan2(y - 96, x - 96) / (2 * pi) + 1) % 1)
        for y in range(192)
        for x in range(192)
        if im.getpixel((x, y))[3] > 32
    ]


def spiral(im, phases, t, w):
    out = im.copy()
    for x, y, p in phases:
        distance = (t - p) % 1
        if distance < 0.22:
            f = (1 - distance / 0.22) * w * 0.86
            r, g, b, a = im.getpixel((x, y))
            out.putpixel(
                (x, y),
                (
                    round(r + (218 - r) * f),
                    round(g + (255 - g) * f),
                    round(b + (218 - b) * f),
                    a,
                ),
            )
    return out


def effect(im, layer, opacity):
    if opacity < 1:
        layer.putalpha(layer.getchannel("A").point(lambda v: round(v * opacity)))
    return Image.alpha_composite(im, layer)


def overlay(im, name, t, w):
    layer = Image.new("RGBA", SIZE)
    d = ImageDraw.Draw(layer)

    def dot(x, y, r, color):
        d.ellipse((x - r, y - r, x + r, y + r), fill=color)

    def stroke(points, color, width):
        d.line(points, fill=color, width=width, joint="curve")

    def bar(box, color, r=2):
        d.rounded_rectangle(box, radius=r, fill=color)

    progress = t * t * (3 - 2 * t)
    if name == "airplane":
        for x, y in [(85, 142), (106, 142), (96, 157)]:
            stroke([(x, y), (x, round(y + 13 * w))], "#82c8ff", 3)
    elif name == "bluetooth":
        for r in (12, 23):
            dx = round(6 * progress)
            d.arc(
                (118 + dx - r, 95 - r, 118 + dx + r, 95 + r),
                -54,
                54,
                fill=AZURE,
                width=4,
            )
    elif name == "extensions":
        # A second puzzle connector snaps into the right socket.
        dx = round(14 * (1 - w))
        bar((145 + dx, 83, 163 + dx, 103), MINT)
        dot(147 + dx, 93, 9, MINT)
    elif name == "key":
        # The fixed key enters a turning keyhole.
        x = round(161 - 14 * w)
        bar((x, 92, x + 19, 125), "#b4c4e0", 6)
        dot(x + 9, 100, 4, INK)
        stroke([(x + 9, 100), (x + 9, 114)], INK, 3)
    elif name == "disk":
        # A read head moves over the platter.
        end = (round(102 + 20 * w), round(83 - 15 * w))
        stroke([(59, 110), end], "#7588c9", 4)
        dot(*end, 3, INK)
    elif name == "display":
        bar((41, 52, 148, 105), "#4877d3", 4)
        bar((47, 59, round(52 + 85 * progress), 64), MINT)
        for y in (75, 86):
            bar((47, y, round(55 + 58 * progress), y + 3), "#d4e7ff")
    elif name == "camera":
        r = round(18 - 11 * w)
        dot(96, 105, 22, "#202742")
        dot(96, 105, r, "#8199e1")
        dot(92, 100, max(2, r // 3), "#d6f6ff")
    elif name == "controller":
        buttons = [(134, 75), (149, 90), (135, 106), (122, 90)]
        x, y = buttons[min(3, int(4 * t))]
        dot(x, y, 7, "#fff4b1")
    elif name == "battery":
        for i in range(4):
            x = 44 + 23 * i
            bar((x, 76, x + 12, 116), MINT if t * 5 > i + 1 else "#287466", 3)
    elif name == "calculator":
        bar((53, 51, 139, 77), "#9de5d9", 4)
        stroke([(99, 63), (106, 59), (106, 72)], INK, 2)
        if t > 0.38:
            stroke([(114, 61), (124, 61), (124, 66), (114, 72), (124, 72)], INK, 2)
        bar((116, 112, 134, 130), "#ffaf99", 4)
    elif name == "keyboard":
        for i in range(3):
            cx = (57, 87, 119)[i]
            cy = (87, 104, 87)[i]
            strength = max(0, 1 - abs(t - (i + 1) / 4) * 5)
            if strength:
                bar(
                    (cx - 5, cy - 4, cx + 6, cy + 4),
                    (255, 221, 125, round(255 * strength)),
                )
    elif name == "document":
        for i in range(3):
            length = round(74 * max(0, min(1, 3 * t - i)))
            if length:
                bar((51, 86 + 17 * i, 51 + length, 89 + 17 * i), INK)
    elif name == "pdf":
        # A page-scanning bar passes through the PDF lettering.
        y = round(72 + 65 * progress)
        bar((47, y, 147, y + 3), "#ffccac")
    elif name == "sheet":
        i = min(5, int(t * 6))
        x = 51 + i % 3 * 32
        y = 98 + i // 3 * 22
        bar((x, y, x + 16, y + 9), "#78e8ad")
    elif name == "presentation":
        d.pieslice((42, 70, 95, 123), 270, 270 + int(270 * progress), fill="#8294ec")
    elif name == "film":
        bar((60, 133, 132, 136), "#8294d3")
        bar((60, 133, round(62 + 69 * t), 136), MINT)
        bar((78, 76, 116, 115), "#aab3e8", 4)
        bar((86, 83, 92, 108), INK)
        bar((100, 83, 106, 108), INK)
    elif name == "headphones":
        for x in (49, 143):
            for i in range(3):
                yy = 90 + i * 9
                stroke([(x - 4, yy), (x + 4, yy)], MINT, 3)
    elif name == "ethernet":
        for i in range(4):
            x = 54 + i * 23
            bar((x, 78, x + 5, 97), MINT if i <= int(4 * t) else "#b57613")
    elif name == "router":
        for i in range(3):
            if (i + 1) / 5 < t:
                dot(65 + i * 28, 128, 5, "#f5ffbd")
        for x in (54, 139):
            d.arc((x - 11, 44, x + 11, 66), 205, 337, fill=AZURE, width=3)
    elif name == "power":
        d.arc((52, 50, 140, 138), -90, -90 + int(355 * progress), fill=MINT, width=7)
    elif name == "sdk":
        for i in range(3):
            if t > (i + 1) / 6:
                bar((61 + i * 25, 143, 78 + i * 25, 147), INK)
    elif name == "share":
        branch = 1 if t < 0.5 else -1
        f = (2 * t) % 1
        dot(round(55 + 79 * f), round(96 + branch * 40 * f), 6, "#fff2ab")
    elif name == "permissions":
        # A turning keyhole on the key head confirms access.
        d.arc(
            (126, 108, 152, 134),
            -90,
            -90 + int(340 * progress),
            fill="#fff3c5",
            width=4,
        )
        if t > 0.45:
            stroke([(128, 120), (133, 125), (147, 112)], INK, 3)
    elif name == "paste":
        for i in range(3):
            y = 104 + i * 15
            bar((61, y, round(62 + 65 * progress), y + 4), AZURE)
    elif name == "copy":
        # Draw a second copy on the exposed back page.
        for i in range(3):
            length = round(27 * max(0, min(1, 3 * t - i)))
            if length:
                bar((116, 83 + 13 * i, 116 + length, 86 + 13 * i), "#404e96")
    elif name == "debug":
        # A scan intersects the beetle and marks the detected fault.
        y = round(68 + 67 * progress)
        bar((49, y, 143, y + 3), MINT)
        if t > 0.5:
            dot(103, 112, 7, "#ffe8aa")
    else:
        raise ValueError(name)
    return effect(im, layer, w)


# The pencil is fixed to the page at its tip and writes a short horizontal stroke.
PARTS["rename"] = (
    lambda x, y, r, g, b: (
        y < 116
        and 70 < x < 167
        and 160 < x + y < 213
        and (red(r, g, b) or r > g + 30 and g > b + 60 or blue(r, g, b) and x < 106)
    ),
    PAPER,
    (11, -2, 7, 1, 1),
    (80, 102),
)


def encode(source):
    name = source.stem
    im = Image.open(source).convert("RGBA")
    parts = split(im, PARTS[name]) if name in PARTS else None
    phases = trace_map(im) if name in {"refresh", "restart", "updates"} else None
    frames = [im]
    for i in range(1, 24):
        t = i / 24
        w = sin(pi * t) ** 2
        if parts:
            fixed, detail, (dx, dy, angle, sx, sy), hinge = parts
            applied = sin(t * 4 * pi) * sin(pi * t) if name == "notifications" else w
            moving = pose(
                detail,
                dx=dx * applied,
                dy=dy * applied,
                angle=angle * applied,
                sx=1 + (sx - 1) * applied,
                sy=1 + (sy - 1) * applied,
                pivot=hinge,
            )
            frame = Image.alpha_composite(fixed, moving)
            # Ease the first and final phase to preserve natural handoffs at occluded edges.
            frame = Image.blend(im, frame, min(1, w * 7))
        elif phases:
            frame = spiral(im, phases, t, w)
        elif name == "cut":
            frame = hinged_cut(im, w)
        elif name == "mail":
            frame = mail_flap(im, w)
        else:
            frame = overlay(im, name, t, w)
        frames.append(frame)
    frames.append(im)
    path = ROOT / "apng" / (name + ".apng")
    tmp = path.with_suffix(".tmp")
    frames[0].save(
        tmp,
        format="PNG",
        save_all=True,
        append_images=frames[1:],
        duration=[50] + [32] * 23 + [80],
        loop=1,
        disposal=0,
        blend=0,
    )
    tmp.replace(path)
    return path


if __name__ == "__main__":
    # archive.apng is generated separately from the real opening/closing zipper animation.
    sources = sorted(p for p in (ROOT / "png").glob("*.png") if p.stem != "archive")
    (ROOT / "apng").mkdir(exist_ok=True)
    with ProcessPoolExecutor(max_workers=4) as pool:
        list(pool.map(encode, sources))
