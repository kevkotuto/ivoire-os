"""Compile the original ivOS dock silhouettes to a palette/RLE animation atlas."""
import io
import itertools
from pathlib import Path
import subprocess
import struct

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SIZE = 78  # three physical samples per 26 pt launcher icon
ICONS = ["fichiers", "recherche", "reglages", "bac", "terminal", "activite", "clipboard"]


def artwork(name, phase):
    # Monochrome masks on a 64-unit grid. The renderer tints the strokes.
    a=phase*1.7
    paths={
        "fichiers": f'<path d="M7 23v-6a6 6 0 0 1 6-6h11q3 0 6 4l2 2h18q7 0 7 7v22q0 7-7 7H14q-7 0-7-7Z"/><path d="M8 {25+a}H56"/>',
        "recherche": f'<g transform="translate({-phase*.6},{-phase*.6})"><circle cx="28" cy="28" r="19.5"/><path d="M42 42l14 14"/></g>',
        "reglages": f'<path d="M8 20H{14+a} M{28+a} 20H56 M8 44H{36-a} M{50-a} 44H56"/><circle cx="{21+a}" cy="20" r="7"/><circle cx="{43-a}" cy="44" r="7"/>',
        "bac": f'<path d="M14 23l2 25q0 8 8 8h16q8 0 8-8l2-25M26 28v17m12-17v17"/><path transform="rotate({-phase*3} 10 16)" d="M9 16h46M23 16v-4q0-5 5-5h8q5 0 5 5v4"/>',
        "terminal": '<path d="M10 15l17 17-17 17M34 49h20"/>',
        "activite": '<path d="M8 27v10m12-19v28M32 8v48m12-36v24m12-17v10"/>',
        "clipboard": '<rect x="21" y="7" width="22" height="12" rx="5"/><path d="M20 13h-3q-5 0-5 6v31q0 6 6 6h28q6 0 6-6V19q0-6-6-6h-3M23 31h18M23 42h12"/>',
    }
    return ('<g stroke="white" stroke-width="4.6" fill="none" '
            'stroke-linejoin="round" stroke-linecap="round">'+paths[name]+'</g>')


def render(name, phase):
    drawing = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">{artwork(name, phase)}</svg>'
    image = subprocess.run(["rsvg-convert", "-w", str(SIZE), "-h", str(SIZE)],
                           input=drawing.encode(), capture_output=True, check=True)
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
