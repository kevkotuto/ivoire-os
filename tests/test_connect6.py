"""Two ivOS machines on one private Unix socket exercise an EL0 TCP/IPv6 exchange."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from tests import server_harness
from tests.server_harness import Guest
from tools.arm64 import build, rust_tools


class Connect6(unittest.TestCase):
    def test_native_client_and_guest_echo(self):
        image = build("release", "server", rust_tools(), extra=("desktop-session","test-connect6"))[0]
        with tempfile.TemporaryDirectory(dir="/tmp", prefix="iv6-") as td:
            wire = Path(td) / "ethernet"
            def options(server):
                args = list(server_harness.QEMU_OPTIONS)
                args[args.index("-netdev")+1] = (f"stream,id=net0,addr.type=unix,addr.path={wire},"
                                                f"server={'on' if server else 'off'}")
                nic = args.index("virtio-net-device,netdev=net0")
                args[nic] += f",mac=52:54:00:00:00:{'01' if server else '02'}"
                return args + ["-device", "ramfb"]
            front, back = options(True), options(False)
            with patch.object(server_harness, "QEMU_OPTIONS", front), Guest(
                kernel_image=image, lab_shell=False, wait_for=("SERVER_STARTED",), timeout=50
            ) as peer:
                with patch.object(server_harness, "QEMU_OPTIONS", back), Guest(
                    kernel_image=image, lab_shell=False, wait_for=("IVOS_CONNECT6_ECHO_OK",), timeout=50
                ) as client:
                    self.assertIsNone(peer.process.poll())
                    self.assertNotIn("IVOS_CONNECT6_FAILED", client.text())
