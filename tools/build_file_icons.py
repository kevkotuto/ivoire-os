"""Rasterize approved ivOS artwork into the native file manager's indexed atlas."""

from functools import lru_cache
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
NAMES = [
    "document",
    "text",
    "pdf",
    "sheet",
    "presentation",
    "picture",
    "film",
    "audio",
    "archive",
    "code",
    "installer",
    "download",
    "paste",
    "user",
    "keyboard",
    "display",
    "ethernet",
]
SIZE = 64


def poses(atlas, name):
    """Encode changed scanline spans against the static indexed sprite."""
    source = Image.open(ROOT / f"docs/design/icones/systeme/apng/{name}.apng")
    bounds = source.convert("RGBA").getchannel("A").getbbox()
    icon_size = 512 + SIZE * SIZE
    start = NAMES.index(name) * icon_size
    art = atlas[start : start + icon_size]
    palette = [tuple(art[i : i + 4]) for i in range(0, 512, 4)]

    @lru_cache(maxsize=8192)
    def nearest(rgba):
        return min(
            range(128),
            key=lambda i: sum((a - b) ** 2 for a, b in zip(rgba, palette[i])),
        )

    def pixels():
        image = source.convert("RGBA").crop(bounds)
        image.thumbnail((SIZE, SIZE), Image.Resampling.LANCZOS)
        frame = Image.new("RGBA", (SIZE, SIZE))
        frame.paste(image, ((SIZE - image.width) // 2, (SIZE - image.height) // 2))
        return list(frame.get_flattened_data())

    base = pixels()
    offsets, runs = [], bytearray()
    for frame in (range(1, 18, 2) if name == "archive" else range(3, 24, 4)):
        source.seek(frame)
        pose = pixels()
        offsets.append(len(runs))
        for y in range(SIZE):
            indices = []
            for x in range(SIZE):
                pos = y * SIZE + x
                if max(abs(a - b) for a, b in zip(base[pos], pose[pos])) <= 3:
                    continue
                if nearest(pose[pos]) != art[512 + pos]:
                    indices.append(x)
            if not indices:
                continue
            first, last = indices[0], indices[-1]
            runs.extend((y, first, last - first + 1))
            for x in range(first, last + 1):
                pos = y * SIZE + x
                runs.append(nearest(pose[pos]) if x in indices else art[512 + pos])
    offsets.append(len(runs))
    return b"".join(i.to_bytes(2, "little") for i in offsets) + runs


def packed(data):
    from itertools import groupby
    body = bytearray()
    offsets = []
    for i in range(0, len(data), 4608):
        offsets.append(len(body))
        body.extend(data[i:i+512])
        for value, group in groupby(data[i+512:i+4608]):
            count = len(list(group))
            while count:
                size = min(count, 255)
                body.extend((size, value))
                count -= size
    offsets.append(len(body))
    return b"".join(n.to_bytes(4, "little") for n in offsets) + body


def main():
    data = bytearray()
    for name in NAMES:
        image = Image.open(ROOT / f"docs/design/icones/systeme/png/{name}.png").convert(
            "RGBA"
        )
        image = image.crop(image.getchannel("A").getbbox())
        image.thumbnail((SIZE, SIZE), Image.Resampling.LANCZOS)
        frame = Image.new("RGBA", (SIZE, SIZE))
        frame.paste(image, ((SIZE - image.width) // 2, (SIZE - image.height) // 2))
        indexed = frame.quantize(colors=128, method=Image.Quantize.FASTOCTREE)
        palette = indexed.getpalette("RGBA")
        data.extend(bytes(palette[:512]).ljust(512, b"\0"))
        data.extend(indexed.tobytes())
    (ROOT / "kernel/assets/file-icons/gallery.idx").write_bytes(data)
    folder = ROOT / "kernel/assets/file-icons"
    (folder / "gallery.rle").write_bytes(packed(data))
    (folder / "zip-poses.idx").write_bytes(poses(data, "archive"))
    motion = bytearray()
    offsets = []
    for name in NAMES[:11]:
        offsets.append(len(motion))
        if name != "archive":
            motion.extend(poses(data, name))
    (folder / "motion.idx").write_bytes(
        b"".join(i.to_bytes(4, "little") for i in offsets) + motion
    )


if __name__ == "__main__":
    main()
