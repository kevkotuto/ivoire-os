"""A failed native filesystem commit must leave the prior language and file intact."""

from contextlib import closing
from pathlib import Path
import tempfile
import unittest

from tests.server_harness import Guest
from tests.test_server_shell import Shell
from tools.arm64 import ROOT


class LocaleVfs(unittest.TestCase):
    def test_commit_failure_restores_file_and_default(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="locale-vfs-") as directory:
            # A valid empty native disk, deliberately too small to hold the boot tree.
            disk = Path(directory) / "tiny.img"
            with disk.open("wb") as handle:
                handle.truncate(64 * 1024)
            with Guest(fs_disk=disk) as guest, closing(Shell(guest.ports["shell"])) as shell:
                shell.read_until(b"/$ ")

                def command(line):
                    return shell.command(line, prompt=b"/$ ")

                self.assertEqual(command("lang --system"), "System language: en\n")
                self.assertEqual(command("lang --system fr"), "cannot save the system language\n")
                self.assertEqual(command("cat /etc/langue"), "/etc/langue: no such file or directory\n")
                self.assertEqual(command("write /etc/langue original content"), "")
                self.assertEqual(command("lang --system fr"), "cannot save the system language\n")
                self.assertEqual(command("cat /etc/langue"), "original content\n")
                self.assertEqual(command("lang --system"), "System language: en\n")
                self.assertEqual(command("lang"), "Language: en\n")


if __name__ == "__main__":
    unittest.main()
