"""Panne de lecture virtio pendant la copie d'un fichier FAT32 dans le tampon du lecteur."""
import hashlib
from pathlib import Path
import struct
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from tests import server_harness
from tests.test_server_shell import Shell
from tools.arm64 import ROOT

SECTOR_SIZE = 512
RESERVED = 32
FAT_SECTORS = 520
ROOT_SECTOR = RESERVED + FAT_SECTORS
TAIL_SECTOR = ROOT_SECTOR + 2
PAYLOAD = b"A" * SECTOR_SIZE + b"lecture integre\n"


def fat32_image(path):
    sectors = ROOT_SECTOR + 66_500
    boot = bytearray(SECTOR_SIZE)
    boot[:3] = b"\xeb\x58\x90"
    struct.pack_into("<HBHB", boot, 11, SECTOR_SIZE, 1, RESERVED, 1)
    struct.pack_into("<II", boot, 32, sectors, FAT_SECTORS)
    struct.pack_into("<I", boot, 44, 2)
    boot[82:90] = b"FAT32   "
    boot[510:] = b"\x55\xaa"

    root = bytearray(SECTOR_SIZE)
    root[:12] = b"DEMO    TXT\x20"
    struct.pack_into("<H", root, 26, 3)
    struct.pack_into("<I", root, 28, len(PAYLOAD))

    with path.open("wb") as disk:
        disk.truncate(sectors * SECTOR_SIZE)
        disk.write(boot)
        disk.seek(RESERVED * SECTOR_SIZE)
        disk.write(struct.pack("<5I", 0x0ffffff8, 0x0fffffff, 0x0fffffff, 4, 0x0fffffff))
        disk.seek(ROOT_SECTOR * SECTOR_SIZE)
        disk.write(root)
        disk.write(PAYLOAD)


def unchanged_digest(path):
    with path.open("rb") as image:
        return hashlib.file_digest(image, "sha256").digest()


class VolumeIo(unittest.TestCase):
    def test_recover_shell_after_a_failed_read_of_the_second_cluster(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="volume-io-") as directory:
            directory = Path(directory).resolve()
            volume = directory / "lecture.img"
            fat32_image(volume)
            before = unchanged_digest(volume)
            fault = directory / "blkdebug.conf"
            # https://qemu.readthedocs.io/en/v11.0.0/devel/testing/blkdebug.html
            fault.write_text('[inject-error]\nevent = "read_aio"\nerrno = "5"\n'
                             f'sector = "{TAIL_SECTOR}"\nonce = "on"\n')

            def launch(args, **options):
                drive = f"file={volume},if=none,id=hd2,format=raw,readonly=on"
                self.assertIn(drive, args)
                # On change uniquement le troisième disque et on le garde en lecture seule.
                debug = f"file=blkdebug:{fault}:{volume},if=none,id=hd2,format=raw,readonly=on"
                return subprocess.Popen([debug if arg == drive else arg for arg in args], **options)

            transport = SimpleNamespace(Popen=launch, PIPE=subprocess.PIPE, STDOUT=subprocess.STDOUT)
            with patch.object(server_harness, "subprocess", transport):
                with server_harness.Guest(volume_disk=volume, lab_volume=True,
                                          wait_for=("shd: listening on ",), timeout=30) as guest:
                    shell = Shell(guest.ports["shell"])
                    try:
                        shell.read_until(b"/$ ")
                        self.assertEqual(shell.command("lang fr", prompt=b"/$ "), "Langue : fr\n")
                        absent = shell.command("lire --volume @volume ABSENT.TXT", prompt=b"/$ ")
                        self.assertEqual(absent, "@volume: fichier absent à la racine FAT32\n")
                        command = "lire --volume @volume DEMO.TXT"
                        failed = shell.command(command, prompt=b"/$ ")
                        self.assertEqual(failed, "@volume: erreur d’E/S pendant la lecture\n")
                        self.assertEqual(shell.command("echo $?", prompt=b"/$ "), "1\n")
                        self.assertEqual(shell.command(command, prompt=b"/$ "), PAYLOAD.decode())
                        self.assertEqual(shell.command("echo $?", prompt=b"/$ "), "0\n")
                        self.assertNotIn("PANIC", guest.text())
                    finally:
                        shell.close()
            self.assertEqual(unchanged_digest(volume), before)
