"""Export sous QEMU sur des copies des trois images fournies, puis contrôle après redémarrage."""
from contextlib import ExitStack
import gzip
import io
from pathlib import Path
import shutil
import tempfile
import unittest
import zipfile

from tests.server_harness import Guest
from tests.test_server_persist import SHELL_READY, session
from tests.test_lecture import fixture_disk
from tools.arm64 import ROOT


class VolumeExport(unittest.TestCase):
    def export_and_reopen(self, family, filename, text, replace=False):
        with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="export-volume-") as directory:
            img = Path(directory) / "test.img"
            fixture = ROOT / "tests/fixtures" / f"{family}-ivoire-test.img.gz"
            with gzip.open(fixture, "rb") as src, img.open("wb") as dst:
                shutil.copyfileobj(src, dst)
            options = dict(volume_disk=img, lab_volume=True, wait_for=SHELL_READY)
            with Guest(**options, volume_writable=True) as guest:
                shell = session(guest)
                try:
                    def command(line):
                        return shell.command(line, prompt=b"/$ ")
                    self.assertEqual(command("lang fr"), "Langue : fr\n")
                    self.assertEqual(command(f"echo {text} > /tmp/original"), "")
                    flags = "--remplacer " if replace else ""
                    action = f"exporter {flags}/tmp/original @volume {filename}"
                    self.assertEqual(command(action + " ; echo $?"), "copie synchronisée et vérifiée\n0\n")
                    if replace:
                        self.assertEqual(command(action + " ; echo $?"), "copie synchronisée et vérifiée\n0\n")
                    else:
                        self.assertTrue(command(action + " ; echo $?").endswith("1\n"))
                    self.assertEqual(command("cat /tmp/original"), text + "\n")
                    self.assertEqual(command(f"lire --volume @volume {filename}"), text + "\n")
                finally:
                    shell.close()
            # Coupure du processus QEMU sans éjection, puis nouvelle VM en lecture seule.
            with Guest(**options) as guest:
                shell = session(guest)
                try:
                    self.assertEqual(shell.command(f"lire --volume @volume {filename}", prompt=b"/$ "), text + "\n")
                    shell.command("echo abc > /tmp/source", prompt=b"/$ ")
                    answer = shell.command("exporter /tmp/source @volume INTERDIT.TXT ; echo $?", prompt=b"/$ ")
                    self.assertTrue(answer.endswith("1\n"), answer)
                finally:
                    shell.close()

    def test_two_sessions_cannot_replace_the_same_new_file(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="exports-concurrents-") as directory:
            img = Path(directory) / "test.img"
            with gzip.open(ROOT / "tests/fixtures/exfat-ivoire-test.img.gz", "rb") as src, img.open("wb") as dst:
                shutil.copyfileobj(src, dst)
            with Guest(volume_disk=img, lab_volume=True, volume_writable=True, wait_for=SHELL_READY) as guest:
                # Connect and authenticate sequentially so only the exports compete.
                with ExitStack() as opened:
                    clients = []
                    for name in ("premier", "second"):
                        client = session(guest)
                        opened.callback(client.close)
                        self.assertEqual(client.command("lang fr", prompt=b"/$ "), "Langue : fr\n")
                        client.command(f"echo {name} > /tmp/{name}", prompt=b"/$ ")
                        clients.append((name, client))
                    for name, client in clients:
                        client.send(f"exporter /tmp/{name} @volume PARTAGE.TXT ; echo $?".encode())
                    results = [(name, client.read_until(b"/$ ").decode().replace("\r", "")) for name, client in clients]
                winners = [name for name, output in results if output == "copie synchronisée et vérifiée\n0\n"]
                self.assertEqual(len(winners), 1, results)
                self.assertEqual(sum(out.endswith("1\n") for _, out in results), 1, results)
                shell = session(guest)
                try:
                    self.assertEqual(shell.command("lire --volume @volume PARTAGE.TXT", prompt=b"/$ "), winners[0] + "\n")
                finally:
                    shell.close()

    def test_multicluster_binary_exports_survive_reboot(self):
        # A binary document with embedded zeroes and accented text, large enough
        # to span several allocation clusters on both formatted fixtures.
        document = io.BytesIO()
        rows = "Numéro,Service,Quantité\r\n" + "".join(f"{i},Équipement,{i % 17}\r\n" for i in range(2200))
        with zipfile.ZipFile(document, "w", compression=zipfile.ZIP_STORED) as archive:
            archive.writestr("inventaire.csv", rows.encode())
        original = document.getvalue()
        self.assertLessEqual(len(original), 65536)
        self.assertGreater(len(original), 32768)
        self.assertNotIn(b"/$ ", original)
        for family in ("fat32", "exfat"):
            with self.subTest(family=family), tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
                disk = Path(directory) / "source.img"
                fixture_disk(disk, {"inventaire.zip": original})
                image = Path(directory) / "export.img"
                fixture = ROOT / "tests/fixtures" / f"{family}-ivoire-test.img.gz"
                with gzip.open(fixture, "rb") as src, image.open("wb") as dst:
                    shutil.copyfileobj(src, dst)
                options = dict(volume_disk=image, lab_volume=True, wait_for=SHELL_READY)
                with Guest(**options, fs_disk=disk, volume_writable=True) as guest:
                    shell = session(guest)
                    try:
                        self.assertEqual(shell.command("lang fr", prompt=b"/$ "), "Langue : fr\n")
                        result = shell.command("exporter /inventaire.zip @volume DONNEES.ZIP ; echo $?", prompt=b"/$ ")
                        self.assertEqual(result, "copie synchronisée et vérifiée\n0\n")
                    finally:
                        shell.close()
                with Guest(**options) as reboot:
                    shell = session(reboot)
                    try:
                        shell.send(b"lire --volume @volume DONNEES.ZIP")
                        self.assertEqual(shell.read_until(b"/$ "), original)
                    finally:
                        shell.close()

    def test_fat32(self):
        self.export_and_reopen("fat32", "NOUVEAU.TXT", "Document FAT32")

    def test_exfat(self):
        self.export_and_reopen("exfat", "NOUVEAU.TXT", "Document exFAT")

    def test_ntfs(self):
        self.export_and_reopen("ntfs", "IVOIRE.TXT", "N" * 22, replace=True)
