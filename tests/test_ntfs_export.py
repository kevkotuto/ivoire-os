"""Exerce l'écriture NTFS hors ligne sur une copie de l'image de test."""
import gzip
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class NtfsExport(unittest.TestCase):
    def test_image_export(self):
        with tempfile.TemporaryDirectory() as directory:
            temp = Path(directory)
            original = temp / "original.img"
            updated = temp / "updated.img"
            with gzip.open(ROOT / "tests/fixtures/ntfs-ivoire-test.img.gz", "rb") as source:
                with original.open("wb") as copy:
                    shutil.copyfileobj(source, copy)
            executable = temp / "ntfs-export"
            subprocess.run(
                ["rustup", "run", "1.95.0", "rustc", "--edition", "2024", "--test",
                 ROOT / "tests/ntfs_export_host.rs", "-o", executable],
                check=True, timeout=30,
            )
            env = dict(os.environ, IVOIRE_NTFS_SOURCE=str(original), IVOIRE_NTFS_RESULT=str(updated))
            subprocess.run([executable], env=env, check=True, timeout=30)
            ntfscat = os.getenv("IVOIRE_NTFSCAT") or shutil.which("ntfscat")
            if ntfscat:
                for image, expected in [
                    (original, b"Lecture NTFS Ivoire OS\n"), (updated, b"Ivoire ecrit sous NTFS\n"),
                ]:
                    value = subprocess.check_output([ntfscat, image, "/IVOIRE.TXT"], timeout=15)
                    self.assertEqual(value, expected)
