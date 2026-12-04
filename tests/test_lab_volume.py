"""Vérifie le troisième disque QEMU, les droits du lecteur et les vrais fichiers."""
import gzip
import hashlib
import os
from pathlib import Path
import shutil
import tempfile
import unittest

from tests.server_harness import Guest
from tests.test_server_persist import SHELL_READY, session
from tools.arm64 import ROOT



def digest(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").digest()


class LabVolume(unittest.TestCase):
    def check_volume(self, source, family, content):
        self.assertTrue(source.is_file(), f"image de référence absente : {source}")
        with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="lab-volume-") as directory:
            image = Path(directory) / "volume.img"
            if source.suffix == ".gz":
                with gzip.open(source, "rb") as original, image.open("wb") as output:
                    shutil.copyfileobj(original, output)
            else:
                shutil.copyfile(source, image)
            before = digest(image)
            with Guest(volume_disk=image, lab_volume=True, wait_for=SHELL_READY, timeout=30) as guest:
                shell = session(guest)
                try:
                    def command(text):
                        return shell.command(text, prompt=b"/$ ")
                    self.assertIn(f"{family} |", command("lire --volume @volume"))
                    self.assertEqual(command("lire --volume @volume IVOIRE.TXT"), content)
                    self.assertEqual(command("cp /bin/lire /tmp/lire"), "")
                    self.assertIn("laboratory volume unavailable",
                                  command("/tmp/lire --volume @volume IVOIRE.TXT"))
                    other = session(guest)
                    try:
                        self.assertEqual(command("ejecter @volume"), "volume ejected\n")
                        response = other.command("lire --volume @volume IVOIRE.TXT ; echo $?", prompt=b"/$ ")
                        self.assertNotIn(content, response)
                        self.assertTrue(response.endswith("1\n"), response)
                        self.assertEqual(command("echo session-active"), "session-active\n")
                    finally:
                        other.close()
                finally:
                    shell.close()
            self.assertEqual(digest(image), before)

    def test_exfat(self):
        source = ROOT / "tests/fixtures/exfat-ivoire-test.img.gz"
        self.check_volume(source, "exFAT", "Lecture exFAT Ivoire OS\n")

    def test_fat32(self):
        source = Path(os.environ.get("IVOIRE_TEST_FAT32", ROOT / "tests/fixtures/fat32-ivoire-test.img.gz"))
        self.check_volume(source, "FAT32", "Lecture FAT32 Ivoire OS\n")

    def test_ntfs(self):
        source = Path(os.environ.get("IVOIRE_TEST_NTFS", ROOT / "tests/fixtures/ntfs-ivoire-test.img.gz"))
        self.check_volume(source, "NTFS", "Lecture NTFS Ivoire OS\n")

    def test_default_server_has_no_lab_capability(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="lab-volume-") as directory:
            image = Path(directory) / "volume.img"
            image.write_bytes(bytes(512))
            with Guest(volume_disk=image, wait_for=SHELL_READY, timeout=30) as guest:
                shell = session(guest)
                try:
                    self.assertIn("laboratory volume unavailable",
                                  shell.command("ejecter @volume", prompt=b"/$ "))
                    self.assertIn("laboratory volume unavailable",
                                  shell.command("lire --volume @volume", prompt=b"/$ "))
                    self.assertEqual(shell.command("lang fr", prompt=b"/$ "), "Langue : fr\n")
                    self.assertEqual(shell.command("ejecter @volume", prompt=b"/$ "),
                                     "volume de laboratoire indisponible\n")
                finally:
                    shell.close()
