"""Build native dock frames from the artwork used in the approved icon gallery."""
import io
import itertools
from pathlib import Path
import subprocess
import struct
from xml.etree import ElementTree as ET

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
ART = ROOT / "docs/design/icones"
SIZE = 52
ICONS = ["lagune/fichiers", "recherche", "reglages", "corbeille",
         "lagune/terminal", "activite", "lagune/clipboard"]


def render(name, phase):
    svg = ET.parse(ART / (name + ".svg")).getroot()
    if name == "lagune/fichiers":
        flap = svg.find(".//*[@class='trace']")
        flap.set("transform", f"translate(0 {-phase * .6})")
    elif name == "recherche":
        for node in list(svg)[1:]:
            node.set("transform", f"translate({-phase} {-phase}) scale({1+phase*.032})")
    elif name == "reglages":
        for i, knob in enumerate(svg.findall(".//{*}g/{*}g/{*}rect")):
            knob.set("x", str(int(knob.get("x")) + (1 if i != 1 else -1) * phase * 2))
    elif name == "corbeille":
        svg[2].set("transform", f"translate(0 {-phase}) rotate({-2*phase} 30 22)")
    image = subprocess.run(["rsvg-convert", "-w", str(SIZE), "-h", str(SIZE)],
                           input=ET.tostring(svg), capture_output=True, check=True)
    return Image.open(io.BytesIO(image.stdout)).convert("RGBA")


def main():
    offsets, data = [], bytearray()
    for i, name in enumerate(ICONS):
        for phase in range(4 if i < 4 else 1):
            indexed = render(name, phase).quantize(colors=64, method=Image.Quantize.FASTOCTREE)
            offsets.append(len(data))
            data.extend(bytes(indexed.getpalette("RGBA")[:256]).ljust(256, b"\0"))
            for value, run in itertools.groupby(indexed.tobytes()):
                remaining = sum(1 for _ in run)
                while remaining:
                    count = min(255, remaining)
                    data.extend((count, value))
                    remaining -= count
    offsets.append(len(data))
    (ROOT / "kernel/assets/dock/gallery.rle").write_bytes(struct.pack("<20I", *offsets) + data)


if __name__ == "__main__":
    main()
