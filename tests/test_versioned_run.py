"""Vérifie l'exécution et la persistance de deux versions d'une application."""
from pathlib import Path
import tempfile
import unittest

from tests.server_harness import Guest
from tests.test_server_persist import session
from tools.arm64 import DISK1


class VersionedRun(unittest.TestCase):
    def check_versions(self, shell, cwd="/"):
        for version, status in [("1.2.3", 42), ("2.0.0-rc.1+05", 1)]:
            with self.subTest(version=version, cwd=cwd):
                self.assertEqual(
                    shell.command(f"run outil@{version} ; echo $?"),
                    f"exit status {status}\n{status}\n{cwd}",
                )
        for missing in ["1.2.4", "2.0.0-rc.1", "2.0.0-rc.1+06"]:
            with self.subTest(missing=missing, cwd=cwd):
                self.assertEqual(shell.command(f"run outil@{missing} ; echo $?"), f"error -2\n1\n{cwd}")

    def test_two_versions_survive_a_boot_from_the_committed_disk(self):
        with tempfile.TemporaryDirectory(dir=DISK1.parent) as directory:
            disk = Path(directory) / "fs.img"
            with disk.open("wb") as image:
                image.truncate(DISK1.stat().st_size)
            with Guest(fs_disk=str(disk)) as guest:
                shell = session(guest)
                try:
                    for command in [
                        "mkdir -p /apps/outil/1.2.3",
                        "mkdir -p /apps/outil/2.0.0-rc.1+05",
                        "cp /bin/hello_exit /apps/outil/1.2.3/app.ivo",
                        "cp /bin/false /apps/outil/2.0.0-rc.1+05/app.ivo",
                        "cp /bin/hello_exit /tmp/outil@1.2.3",
                    ]:
                        self.assertEqual(shell.command(command), "/")
                    self.assertEqual(shell.command("cd /tmp"), "/tmp")
                    self.check_versions(shell, "/tmp")
                    for path in ["/tmp/outil@1.2.3", "./outil@1.2.3"]:
                        self.assertEqual(
                            shell.command(f"run {path} ; echo $?"), "exit status 42\n0\n/tmp",
                        )
                    for selector in [
                        "outil@1.2", "outil@01.2.3", "outil@1.2.3-01", "outil@1.2.3+foo..bar",
                        "outil@@1.2.3", "..@1.2.3", "o%util@1.2.3", f"{'x' * 64}@1.2.3",
                    ]:
                        with self.subTest(invalid=selector):
                            self.assertEqual(
                                shell.command(f"run {selector} ; echo $?"),
                                "run: usage: run <name>@<exact version>\n2\n/tmp",
                            )
                    self.assertEqual(shell.command("sync"), "synced generation 1\n/tmp")
                finally:
                    shell.close()
            with Guest(fs_disk=str(disk)) as guest:
                shell = session(guest)
                try:
                    self.check_versions(shell)
                finally:
                    shell.close()
