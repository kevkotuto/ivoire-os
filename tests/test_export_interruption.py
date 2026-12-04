"""Injection d'une erreur d'écriture sur le répertoire d'un volume FAT32."""
import errno
import gzip
from pathlib import Path
import re
import shutil
import signal
import struct
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from tests import server_harness
from tests.test_server_persist import SHELL_READY, session
from tools.arm64 import ROOT


SECTOR = 512
ORIGINAL = "Lecture FAT32 Ivoire OS\n"
SOURCE = "Document local a conserver\n"


def read_sector(image, number):
    with image.open("rb") as file:
        file.seek(number * SECTOR)
        return file.read(SECTOR)


class ExportInterruption(unittest.TestCase):
    def test_failed_directory_write_preserves_source_and_preexisting_file(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="export-interruption-") as directory:
            directory = Path(directory).resolve()
            volume = directory / "echange.img"
            fixture = ROOT / "tests/fixtures/fat32-ivoire-test.img.gz"
            with gzip.open(fixture, "rb") as source, volume.open("wb") as target:
                shutil.copyfileobj(source, target)

            boot = read_sector(volume, 0)
            sector_size, sectors_per_cluster, reserved, fat_count = struct.unpack_from("<HBHB", boot, 11)
            fat_size, _, root_cluster = struct.unpack_from("<III", boot, 36)
            self.assertEqual(sector_size, SECTOR)
            root = reserved + fat_count * fat_size + (root_cluster - 2) * sectors_per_cluster
            root_before = read_sector(volume, root)
            self.assertIn(b"IVOIRE  TXT", root_before)
            self.assertNotIn(b"NOUVEAU TXT", root_before)

            fault = directory / "blkdebug.conf"
            fault.write_text('[inject-error]\nevent = "write_aio"\n'
                             f'errno = "{errno.EIO}"\nsector = "{root}"\nonce = "on"\n')

            def launch(args, **options):
                drive = f"file={volume},if=none,id=hd2,format=raw,cache=writeback"
                self.assertEqual(args.count(drive), 1)
                debug = f"file=blkdebug:{fault}:{volume},if=none,id=hd2,format=raw,cache=writeback"
                traced = [debug if arg == drive else arg for arg in args]
                traced += ["-trace", "enable=virtio_blk_handle_write"]
                traced += ["-trace", "enable=virtio_blk_rw_complete"]
                return subprocess.Popen(traced, **options)

            transport = SimpleNamespace(Popen=launch, PIPE=subprocess.PIPE, STDOUT=subprocess.STDOUT)
            options = dict(volume_disk=volume, lab_volume=True, wait_for=SHELL_READY, timeout=40)
            with patch.object(server_harness, "subprocess", transport):
                with server_harness.Guest(**options, volume_writable=True) as guest:
                    shell = session(guest)
                    try:
                        def command(text):
                            return shell.command(text, prompt=b"/$ ")

                        self.assertEqual(command("lang fr"), "Langue : fr\n")
                        self.assertEqual(command("lire --volume @volume IVOIRE.TXT"), ORIGINAL)
                        self.assertEqual(command(f"echo {SOURCE.rstrip()} > /tmp/source"), "")
                        error = command("exporter /tmp/source @volume NOUVEAU.TXT ; echo $?")
                        self.assertEqual(error, "exporter: erreur d’écriture du volume\n1\n")
                        self.assertEqual(command("cat /tmp/source"), SOURCE)
                        self.assertNotIn("PANIC", guest.text())
                    finally:
                        shell.close()
            self.assertEqual(guest.process.returncode, -signal.SIGKILL)
            log = guest.text()
            request = re.search(rf"virtio_blk_handle_write (vdev \S+ req \S+) sector {root} nsectors 1\b", log)
            self.assertIsNotNone(request)
            self.assertRegex(log[request.end():],
                             rf"virtio_blk_rw_complete {re.escape(request[1])} ret -{errno.EIO}\b")
            self.assertEqual(read_sector(volume, root), root_before)

            with server_harness.Guest(**options) as reboot:
                shell = session(reboot)
                try:
                    self.assertEqual(shell.command("lang fr", prompt=b"/$ "), "Langue : fr\n")
                    self.assertEqual(shell.command("lire --volume @volume IVOIRE.TXT", prompt=b"/$ "), ORIGINAL)
                    self.assertEqual(shell.command("lire --volume @volume NOUVEAU.TXT ; echo $?", prompt=b"/$ "),
                                     "@volume: fichier absent à la racine FAT32\n1\n")
                finally:
                    shell.close()
