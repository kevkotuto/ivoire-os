"""Check which services and programs the ordinary ARM64 server ships."""
import json
import socket
import tempfile
import unittest

from tests.server_harness import Guest
from tools.arm64 import ROOT
from tools.build_user import LAB_SHELL_PROGRAMS, VERSION_CATALOG


class ServerSecurity(unittest.TestCase):
    def assert_server_has_no_shell(self, guest):
        with socket.create_connection(("127.0.0.1", guest.ports["echo"]), timeout=10) as ch:
            message = b"production echo"
            ch.sendall(message)
            with ch.makefile("rb") as receive:
                self.assertEqual(receive.read(len(message)), message)

        # slirp may accept the host TCP connection before the guest rejects it.
        try:
            with socket.create_connection(("127.0.0.1", guest.ports["shell"]), timeout=10) as ch:
                self.assertEqual(ch.recv(1024), b"", "port 2222 returned data")
        except (ConnectionRefusedError, ConnectionResetError):
            pass
        self.assertIsNone(guest.process.poll())
        self.assertNotIn("shd:", guest.text())

        image = guest.image.read_bytes()
        for marker in (b"password: ", b"bin/shd", b"ivoire shell ("):
            self.assertNotIn(marker, image)

    def test_ordinary_server_refuses_shell(self):
        with Guest(lab_shell=False) as guest:
            self.assert_server_has_no_shell(guest)
        user = ROOT / "build/user"
        manifest = json.loads((user / "manifest.json").read_text())
        catalog_names = {
            line.split("\t", 1)[0]
            for line in (user / VERSION_CATALOG).read_text().splitlines()[1:]
        }
        self.assertEqual(catalog_names, manifest.keys())
        self.assertIn("echod", manifest)
        for name in LAB_SHELL_PROGRAMS:
            self.assertNotIn(name, manifest)
            self.assertFalse((user / f"{name}.elf").exists())

    def test_embedded_init_with_lab_volume_still_requires_shell_opt_in(self):
        with tempfile.NamedTemporaryFile(dir=ROOT / "build") as volume:
            volume.truncate(512)
            volume.flush()
            with Guest(lab_shell=False, lab_volume=True, volume_disk=volume.name) as guest:
                self.assert_server_has_no_shell(guest)


if __name__ == "__main__":
    unittest.main()
