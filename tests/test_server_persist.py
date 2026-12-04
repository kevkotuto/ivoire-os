"""Vérifie la reprise après coupure et la protection d'une image persistante corrompue."""
import hashlib
import shutil
import tempfile
import time
import unittest
from pathlib import Path

from tests.server_harness import Guest
from tests.test_server_shell import Shell
from tools.arm64 import DISK1

SHELL_READY = ("shd: listening on ",)


def session(guest):
    # Le premier TCP peut arriver pendant l'amorçage du réseau émulé.
    # Réessayer la poignée de main seule, avant toute mutation du volume.
    deadline = time.monotonic() + 14
    while time.monotonic() < deadline:
        shell = None
        try:
            shell = Shell(guest.ports["shell"], password=None)
            shell.connection.settimeout(3)
            shell.read_until(b"password: ")
            shell.send(b"ivoire")
            shell.read_until(b"Type help.\n")
            shell.read_until(b"$ ")
            shell.connection.settimeout(15)
            return shell
        except (OSError, EOFError):
            if shell is not None:
                shell.close()
            time.sleep(0.05)
    raise AssertionError("session QEMU inaccessible\n" + guest.text())


class Persistence(unittest.TestCase):
    def test_synced_files_survive_kill_9_and_unsynced_ones_do_not(self):
        with tempfile.TemporaryDirectory(dir=DISK1.parent) as directory:
            disk = Path(directory) / "fs.img"
            shutil.copyfile(DISK1, disk)
            with Guest(fs_disk=disk, wait_for=SHELL_READY, timeout=40) as first:
                shell = session(first)
                shell.command("mkdir tmp/keep")
                shell.command("write tmp/keep/note durable text")
                shell.command("echo first line > tmp/keep/redirected ; echo second line >> tmp/keep/redirected ; echo piped | cat > tmp/keep/piped")
                self.assertTrue(shell.command("sync").startswith("synced generation 1"))
                shell.command("echo late >> tmp/keep/redirected")  # after the sync: not durable
                shell.command("write tmp/keep/late written after the sync")
                shell.command("mkdir tmp/lost")
                shell.close()
            # the guest is gone without any shutdown: boot again from the same disk
            with Guest(fs_disk=disk, wait_for=SHELL_READY, timeout=40) as second:
                shell = session(second)
                self.assertEqual(shell.command("cat tmp/keep/note"), "durable text\n/")
                # data written through redirections (open files with a cursor, written by other processes) is as durable as `write`
                self.assertEqual(shell.command("cat tmp/keep/redirected"), "first line\nsecond line\n/")
                self.assertEqual(shell.command("cat tmp/keep/piped"), "piped\n/")
                self.assertTrue(shell.command("cat tmp/keep/late").startswith("tmp/keep/late: no such file or directory"))
                self.assertNotIn("lost", shell.command("ls tmp"))
                self.assertIn("sh\n", shell.command("ls bin"))
                self.assertEqual(shell.command("run /bin/hello_exit"), "exit status 42\n/")
                # the next commit is the next generation
                shell.command("write tmp/keep/more second boot")
                self.assertTrue(shell.command("sync").startswith("synced generation 2"))
                shell.close()
            with Guest(fs_disk=disk, wait_for=SHELL_READY, timeout=40) as third:
                shell = session(third)
                self.assertEqual(shell.command("cat tmp/keep/more"), "second boot\n/")
                self.assertEqual(shell.command("cat tmp/keep/note"), "durable text\n/")
                shell.close()

    def test_damaged_superblocks_are_never_overwritten(self):
        with tempfile.TemporaryDirectory(dir=DISK1.parent) as directory:
            disk = Path(directory) / "fs.img"
            with disk.open("wb") as image:
                image.truncate(DISK1.stat().st_size)

            with Guest(fs_disk=disk, wait_for=SHELL_READY, timeout=40) as guest:
                shell = session(guest)
                try:
                    for generation, version in [(1, "une"), (2, "deux")]:
                        shell.command(f"write tmp/note version {version}")
                        self.assertTrue(shell.command("sync").startswith(f"synced generation {generation}\n"))
                finally:
                    shell.close()

            # Les deux premiers secteurs portent les superblocs et leur CRC final.
            damaged = bytearray(disk.read_bytes())
            for sector in (0, 512):
                self.assertEqual(damaged[sector:sector + 4], b"IVSB")
                damaged[sector + 508] ^= 1
            disk.write_bytes(damaged)
            before = hashlib.sha256(damaged).digest()

            with Guest(fs_disk=disk, wait_for=SHELL_READY, timeout=40) as guest:
                shell = session(guest)
                try:
                    shell.command("write tmp/volatile encore actif")
                    self.assertEqual(shell.command("cat tmp/volatile"), "encore actif\n/")
                    self.assertEqual(shell.command("sync"), "error -5\n/")
                finally:
                    shell.close()

            self.assertEqual(hashlib.sha256(disk.read_bytes()).digest(), before)


if __name__ == "__main__":
    unittest.main()
