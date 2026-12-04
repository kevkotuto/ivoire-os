"""Compile external C sources and execute the resulting .ivo in the ARM64 guest."""
from pathlib import Path
import tempfile
import unittest

from tests.server_harness import Guest
from tests.test_lecture import fixture_disk
from tests.test_server_persist import session
from tools.sdk import ROOT, SDK, build


class NativeSdk(unittest.TestCase):
    def test_examples(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as temp:
            directory = Path(temp)
            app = directory / "bonjour.ivo"
            library = directory / "couleurs.ivlib"
            build("app", [SDK / "examples/bonjour.c"], app)
            build("lib", [SDK / "examples/couleurs.c"], library)
            palette = directory / "palette.ivo"
            build("app", [SDK / "examples/palette.c"], palette)
            header = library.read_bytes()
            self.assertEqual(header[:6], b"\x7fELF\x02\x01")
            self.assertEqual(header[16:20], b"\x03\x00\xb7\x00")
            disk = directory / "sdk.img"
            fixture_disk(disk, {app.name: app.read_bytes(), palette.name: palette.read_bytes(),
                                library.name: header, "invalid.ivlib": b"broken",
                                "writable.ivlib": header[:68] + (7).to_bytes(4, "little") + header[72:]})
            with Guest(fs_disk=disk) as guest:
                shell = session(guest)
                try:
                    response = shell.command("run /bonjour.ivo ; echo $?")
                    self.assertIn("Bonjour depuis le SDK ivOS !\n", response)
                    self.assertIn("exit status 0", response)
                    result = shell.command("run /palette.ivo --lib /couleurs.ivlib")
                    self.assertIn("ivlib_rgb OK\nexit status 0", result)
                    for name in ["invalid.ivlib", "writable.ivlib"]:
                        self.assertIn("exit status 2", shell.command(f"run /palette.ivo --lib /{name}"))
                    self.assertIn("exit status 2", shell.command("run /palette.ivo"))
                finally:
                    shell.close()
