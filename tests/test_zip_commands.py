"""Création et extraction ZIP via le shell ARM64 et le lecteur ZIP de Python."""
import io
from pathlib import Path
import tempfile
import unittest
import zipfile

from tests.server_harness import Guest
from tests.test_lecture import fixture_disk
from tests.test_server_shell import Shell
from tools.arm64 import ROOT


def archive(entries):
    target = io.BytesIO()
    with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as stream:
        for name, data in entries:
            stream.writestr(name, data)
    return target.getvalue()


class ZipCommands(unittest.TestCase):
    def test_tools_inside_guest(self):
        data = b"ivOS-archives\n" * 100
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            disk = Path(tmp) / "archives.img"
            fixture_disk(disk, {
                "message": data, "empty": b"",
                "external.zip": archive([("dir/", b""), ("dir/message", data), ("empty", b"")]),
                "unsafe.zip": archive([("good", data), ("../outside", b"invalid")]),
            })
            with Guest(fs_disk=disk) as guest:
                shell = Shell(guest.ports["shell"])
                self.addCleanup(shell.close)
                shell.read_until(b"/$ ")

                def command(line):
                    return shell.command(line, prompt=b"/$ ")

                self.assertEqual(command("lang fr"), "Langue : fr\n")
                self.assertEqual(command("zip /tmp/new.zip /message /empty"), "")
                self.assertEqual(command("lire /tmp/new.zip"), "message\nempty\n")
                shell.send(b"cat /tmp/new.zip")
                emitted = shell.read_until(b"/$ ")
                with zipfile.ZipFile(io.BytesIO(emitted)) as result:
                    self.assertEqual(result.read("message"), data)
                    self.assertEqual(result.read("empty"), b"")
                    self.assertEqual(result.getinfo("message").compress_type, zipfile.ZIP_DEFLATED)
                    self.assertLess(result.getinfo("message").compress_size, len(data))
                self.assertEqual(command("unzip /external.zip -d /tmp/restored"), "")
                self.assertEqual(command("cat /tmp/restored/dir/message"), data.decode())
                self.assertIn("existante", command("unzip /external.zip -d /tmp/restored"))
                self.assertEqual(command("cat /tmp/restored/dir/message"), data.decode())
                self.assertIn("invalide", command("unzip /unsafe.zip -d /tmp/rejected"))
                self.assertNotIn("rejected", command("ls /tmp"))
                self.assertNotIn("outside", command("ls /tmp"))
