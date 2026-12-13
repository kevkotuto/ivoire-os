"""Host tests for the private IVIM import, independent of desktop rendering."""
import hashlib
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest
import zlib

from tools import media_preview as media
from tools.ssh_admin import ensure_data_disk


class MediaPreview(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.disk = self.folder / "data.img"

    def read_files(self):
        self.assertEqual(ensure_data_disk(self.folder), self.disk)
        disk = self.disk.read_bytes()
        block = disk[512:1024]
        magic, version, generation, size, checksum = struct.unpack_from("<4sIQQI", block)
        self.assertEqual((magic, version, generation), (b"IVSB", 1, 1))
        self.assertEqual(zlib.crc32(block[:-4]), int.from_bytes(block[-4:], "little"))
        start = (len(disk) // 2) + 512
        image = disk[start:start + size]
        self.assertEqual(zlib.crc32(image), checksum)
        marker, version, count, reserved = struct.unpack_from("<4sIII", image)
        self.assertEqual((marker, version, reserved), (b"IVIM", 1, 0))
        directories = [""]
        files = {}
        cursor = 16
        for _ in range(count):
            depth, kind, length = struct.unpack_from("<HBB", image, cursor)
            cursor += 4
            self.assertTrue(1 <= length <= 63)
            self.assertTrue(1 <= depth <= len(directories))
            directories = directories[:depth]
            name = image[cursor:cursor + length].decode()
            cursor += length
            path = directories[-1] + "/" + name
            if kind == 2:
                directories.append(path)
            else:
                self.assertEqual(kind, 1)
                size, = struct.unpack_from("<I", image, cursor)
                self.assertLessEqual(size, 1 << 20)
                cursor += 4
                files[path] = image[cursor:cursor + size]
                cursor += size
        self.assertEqual(cursor, len(image))
        return files

    def test_sources_are_only_copied_and_existing_disk_is_untouched(self):
        source = self.folder / "Café.html"
        source.write_bytes(b"<script>throw 'never run'</script>")
        media.create_disk(self.disk, [source])
        self.assertEqual(self.read_files(), {"/home/Café.html": source.read_bytes()})
        saved = self.disk.read_bytes()
        with self.assertRaises(FileExistsError):
            media.create_disk(self.disk, [])
        self.assertEqual(self.disk.read_bytes(), saved)

    def test_refuse_invalid_imports_without_publishing(self):
        source = self.folder / "source.js"
        source.write_bytes(b"")
        with self.assertRaises(ValueError):
            media.create_disk(self.disk, [source, source])
        source.write_bytes(bytes(1 + (1 << 20)))
        with self.assertRaises(ValueError):
            media.create_disk(self.disk, [source])
        with self.assertRaises(ValueError):
            media.preview(b"bad", "raw", "300x200")
        self.assertFalse(self.disk.exists())

    @unittest.skipUnless(shutil.which("ffmpeg") and shutil.which("ffprobe"), "FFmpeg required")
    def test_formats(self):
        def generate(name, pattern, *options):
            path = self.folder / name
            subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-f", "lavfi", "-i",
                            pattern, *options, str(path)], check=True)
            return path

        still = "testsrc2=size=96x54:duration=1"
        movie = "testsrc2=size=128x72:duration=1"
        audio = "sine=frequency=440:duration=0.5"
        cases = [
            generate("image.png", still, "-frames:v", "1"),
            generate("image.jpg", still, "-frames:v", "1"),
            generate("film.mp4", movie, "-c:v", "mpeg4"),
            generate("film.mov", movie, "-c:v", "mpeg4"),
            generate("son.wav", audio),
            generate("son.m4a", audio),
        ]
        encoders = subprocess.check_output(["ffmpeg", "-v", "error", "-encoders"], text=True)
        for ext, encoder in (("webp", "libwebp"), ("avif", "libaom-av1")):
            if encoder in encoders:
                cases.append(generate(f"image.{ext}", still, "-frames:v", "1", "-c:v", encoder))
        if "libmp3lame" in encoders:
            cases.append(generate("son.mp3", audio))
        for original, alias in (("image.jpg", "image.jpeg"), ("son.wav", "son.wave")):
            cases.append(Path(shutil.copyfile(self.folder / original, self.folder / alias)))
        raw = self.folder / "photo.raw"
        raw.write_bytes(bytes([255, 0, 0]) * (32 * 18))
        cases.append(raw)
        media.create_disk(self.disk, cases, raw_size="32x18")
        files = self.read_files()
        for path in cases:
            with self.subTest(path=path.name):
                original = path.read_bytes()
                self.assertEqual(files["/home/" + path.name], original)
                key = hashlib.sha256(original).hexdigest()
                cache = files[f"/previews/{key[:2]}/{key[2:]}"]
                signature, w, h, count, fps, label = struct.unpack_from("<4s4H64s", cache)
                self.assertEqual(signature, b"IVP1")
                self.assertTrue(label.rstrip(b"\0").decode("ascii"))
                pixels = cache[76:]
                stride = w * h * 2
                self.assertEqual(len(pixels), count * stride)
                if path.suffix in {".mp4", ".mov"}:
                    self.assertEqual((w, h, count, fps), (240, 136, 8, 4))
                    self.assertNotEqual(pixels[:stride], pixels[stride:2 * stride])
                else:
                    self.assertEqual((w, h, count, fps), (320, 180, 1, 1))
                    if path == raw:
                        self.assertGreater(int.from_bytes(pixels[:2], "little") >> 11, 28)
                    else:
                        self.assertGreater(len(set(pixels)), 1)
