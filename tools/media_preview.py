"""Prepare a NEW, unencrypted ivOS disk from trusted local files.

python3 -m tools.media_preview build/demo/data.img image.jpg clip.mp4 son.m4a page.html
python3 -m tools.media_preview build/raw/data.img --raw-size 320x240 --raw-format rgb24 photo.raw

Run before desktop.install in a new VM directory. Anyone with the disk can
enroll the initial account. Only the originals and visual previews are stored.
RAW here means headerless raster data, not proprietary camera formats.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import struct
import subprocess
import tempfile
import unicodedata
import zlib

from tools.ssh_admin import DATA_DISK_BYTES, sync_directory

SECTOR = 512
MAX_FILE = 1 << 20
MAX_TOTAL = 4 << 20
MAX_NODES = 256
SLOT_BYTES = (DATA_DISK_BYTES // SECTOR - 2) // 2 * SECTOR
HEADER = struct.Struct("<4s4H64s")
STILL = {"png": "png_pipe", "jpg": "jpeg_pipe", "jpeg": "jpeg_pipe",
         "webp": "webp_pipe", "avif": "mov", "raw": "rawvideo"}
AUDIO = {"mp3": "mp3", "m4a": "mov", "wav": "wav", "wave": "wav"}
VIDEO = {"mov": "mov", "mp4": "mov"}
RAW_BYTES = {"rgb24": 3, "rgba": 4, "gray": 1, "gray16le": 2, "rgb48le": 6}
TEXT = {"txt", "md", "js", "mjs", "html", "htm", "css", "json"}


def decode(command):
    try:
        return subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True,
                              check=True, timeout=15).stdout
    except subprocess.CalledProcessError as exc:
        raise ValueError(f"{command[0]} a refusé le média (format ou codec invalide)") from exc
    except subprocess.TimeoutExpired as exc:
        raise ValueError(f"délai de décodage dépassé par {command[0]}") from exc


def preview(data, ext, raw_size=None, raw_format="rgb24"):
    if ext in TEXT:
        return None  # Native source preview only. Never pass scripts to an interpreter.
    kind = (STILL | AUDIO | VIDEO).get(ext)
    if kind is None:
        raise ValueError(f"extension inconnue .{ext}")
    args = ["-v", "error", "-max_alloc", str(128 << 20), "-protocol_whitelist", "file",
            "-threads", "1", "-max_pixels", str(32 << 20), "-f", kind]
    if ext == "raw":
        if not raw_size or not re.fullmatch(r"[1-9]\d{0,5}x[1-9]\d{0,5}", raw_size):
            raise ValueError("indiquer --raw-size LARGEURxHAUTEUR")
        w, h = map(int, raw_size.split("x"))
        if w * h * RAW_BYTES[raw_format] != len(data):
            raise ValueError("taille incompatible avec les dimensions et le format RAW")
        args += ["-video_size", raw_size, "-pixel_format", raw_format]
    if kind == "mov":
        args += ["-enable_drefs", "0"]
    audio = ext in AUDIO
    video = ext in VIDEO
    width, height, frames, fps = (240, 136, 8, 4) if video else (320, 180, 1, 1)
    # MOV may seek back to the first sample. Decode an immutable local copy
    # of exactly the bytes hashed and exported, never a URL or a playlist.
    with tempfile.NamedTemporaryFile() as source:
        source.write(data)
        source.flush()
        args += ["-i", source.name]
        selector = "a:0" if audio else "V:0"
        info = json.loads(decode(["ffprobe", *args, "-select_streams", selector,
                                  "-show_entries", "stream=codec_name,width,height,sample_rate",
                                  "-of", "json"]))
        if not info.get("streams"):
            raise ValueError("aucune piste compatible")
        stream = info["streams"][0]
        codec = stream.get("codec_name", "?").upper()
        if audio:
            legend = f"{ext.upper()} / {codec} / {stream.get('sample_rate', '?')} Hz / Onde"
            graph = ("[0:a:0]atrim=duration=30,aresample=16000,aformat=channel_layouts=mono,"
                     "showwavespic=s=320x180:colors=0x35ddca:scale=sqrt[out]")
            filters = ["-filter_complex", graph, "-map", "[out]"]
        else:
            legend = f"{ext.upper()} / {codec} / {stream['width']} x {stream['height']}"
            # Duplicate the final frame of very short clips to complete the loop.
            motion = "tpad=stop_mode=clone:stop_duration=2,fps=4:start_time=0," if video else ""
            graph = (f"{motion}scale={width}:{height}:force_original_aspect_ratio=decrease:"
                     f"flags=lanczos,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2:color=0x101b2c")
            filters = ["-map", "0:V:0", "-vf", graph]
        pixels = decode(["ffmpeg", "-nostdin", "-xerror", *args, *filters,
                         "-frames:v", str(frames), "-threads", "1", "-pix_fmt", "rgb565le",
                         "-f", "rawvideo", "pipe:1"])
    if len(pixels) != width * height * frames * 2:
        raise ValueError("aperçu incomplet")
    return HEADER.pack(b"IVP1", width, height, frames, fps, legend.encode("ascii")[:63]) + pixels


def snapshot(paths, raw_size=None, raw_format="rgb24"):
    home = {"Documents": {}, "Téléchargements": {}}
    cache = {}
    used = 0
    for path in paths:
        name = unicodedata.normalize("NFC", path.name)
        if (name.startswith(".") or not name.isprintable() or len(name.encode()) > 63
                or name in home or not stat.S_ISREG(path.lstat().st_mode)):
            raise ValueError(f"nom en double, réservé, trop long ou fichier irrégulier {name!r}")
        with path.open("rb") as source:
            data = source.read(MAX_FILE + 1)
        if len(data) > MAX_FILE:
            raise ValueError(f"{name} dépasse 1 Mio")
        home[name] = data
        used += len(data)
        try:
            content = preview(data, path.suffix[1:].lower(), raw_size, raw_format)
        except ValueError as exc:
            raise ValueError(f"{name} — {exc}") from exc
        if content:
            # tmpfs NAME_MAX is 63, so store the full hex digest in two components.
            key = hashlib.sha256(data).hexdigest()
            bucket = cache.setdefault(key[:2], {})
            if key[2:] not in bucket:
                bucket[key[2:]] = content
                used += len(content)
        # Leave space for enrollment, settings and trash records.
        if used > min(MAX_TOTAL, SLOT_BYTES) - 65536 or len(home) + len(cache) + sum(
                len(b) for b in cache.values()) + 2 > MAX_NODES - 16:
            raise ValueError("capacité du volume dépassée, réduire la sélection")

    records = bytearray()
    count = 0

    def visit(folder, depth):
        nonlocal count
        for label, value in folder.items():
            raw = label.encode()
            directory = isinstance(value, dict)
            records.extend(struct.pack("<HBB", depth, 2 if directory else 1, len(raw)) + raw)
            count += 1
            if directory:
                visit(value, depth + 1)
            else:
                records.extend(struct.pack("<I", len(value)))
                records.extend(value)

    visit({"home": home, "previews": cache}, 1)
    return struct.pack("<4sIII", b"IVIM", 1, count, 0) + records


def create_disk(output, paths, **settings):
    if output.exists() or output.is_symlink():
        raise FileExistsError(f"{output} existe déjà")
    image = snapshot(paths, **settings)
    block = bytearray(SECTOR)
    struct.pack_into("<4sIQQI", block, 0, b"IVSB", 1, 1, len(image), zlib.crc32(image))
    struct.pack_into("<I", block, SECTOR - 4, zlib.crc32(block[:-4]))
    output.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=output.parent) as disk:
        disk.truncate(DATA_DISK_BYTES)
        disk.seek(SECTOR)  # First generation goes in slot one.
        disk.write(block)
        disk.seek(2 * SECTOR + SLOT_BYTES)
        disk.write(image)
        disk.flush()
        os.fsync(disk.fileno())
        os.link(disk.name, output)  # Never replace a disk, even under concurrent installation.
    sync_directory(output.parent)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("output", type=Path)
    parser.add_argument("paths", nargs="+", type=Path)
    parser.add_argument("--raw-size")
    parser.add_argument("--raw-format", choices=RAW_BYTES, default="rgb24")
    args = parser.parse_intermixed_args()
    try:
        create_disk(**vars(args))
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
    print(f"{args.output} — disque privé non chiffré, compte initial à créer dans ivOS")


if __name__ == "__main__":
    main()
