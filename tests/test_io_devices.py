"""Exercise boot-time virtio-mmio inventory with real QEMU device models."""
from pathlib import Path
import re
import socket
import tempfile
import unittest
from unittest.mock import patch

from tests import server_harness
from tests.server_harness import Guest
from tools.arm64 import DISK1, build, rust_tools


DEVICE_LINE = re.compile(
    r"^IO_DEVICE virtio-mmio slot=([0-9a-f]{2}) id=([0-9a-f]{8}) "
    r"kind=([a-z]+) driver=([a-z]+)(?: name=([^\r\n]+))?$", re.MULTILINE,
)


class IoDevices(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.image, _, _ = build("debug", "server", rust_tools())

    def inventory(self, guest):
        log = guest.text()
        self.assertNotIn("PANIC", log)
        self.assertNotIn("IO_INVENTORY virtio-mmio unavailable", log)
        self.assertNotIn("CONSOLE_ENTREE_PRETE", log)
        boot = log.index("SERVER_STARTED")
        matches = list(DEVICE_LINE.finditer(log))
        self.assertEqual(len(matches), log.count("IO_DEVICE "), log)
        self.assertTrue(all(entry.start() < boot for entry in matches), log)
        slots = [int(entry[1], 16) for entry in matches]
        self.assertEqual(slots, sorted(set(slots)), log)
        self.assertTrue(all(slot < 32 for slot in slots), log)
        return [(int(entry[2], 16), entry[3], entry[4], entry[5]) for entry in matches]

    def check_network(self, guest):
        data = b"inventory does not claim the network device"
        with socket.create_connection(("127.0.0.1", guest.ports["echo"]), timeout=10) as client:
            client.sendall(data)
            with client.makefile("rb") as reader:
                self.assertEqual(reader.read(len(data)), data)

    def test_default_server_lists_network_and_two_disks_only(self):
        with Guest(kernel_image=self.image, lab_shell=False) as guest:
            self.assertCountEqual(self.inventory(guest), [
                (1, "network", "compiled", None), (2, "block", "compiled", None), (2, "block", "compiled", None),
            ])
            self.check_network(guest)

    def test_local_input_without_devices_keeps_running_without_a_console(self):
        image, _, _ = build("release", "server", rust_tools(), extra=("local-input",))
        with Guest(kernel_image=image, lab_shell=False, wait_for=("echod : en attente sur 7",)) as guest:
            self.check_network(guest)
            self.assertNotIn("CONSOLE_ENTREE_", guest.text())

    def test_added_input_rng_disk_and_unhandled_device(self):
        peripherals = ["-device", "virtio-keyboard-device", "-device", "virtio-mouse-device",
                       "-device", "virtio-balloon-device"]
        with tempfile.TemporaryDirectory(dir=DISK1.parent, prefix="inventory-") as directory:
            disk = Path(directory) / "extra.img"
            disk.write_bytes(bytes(512))
            with patch.object(server_harness, "QEMU_OPTIONS", [*server_harness.QEMU_OPTIONS, *peripherals]):
                with Guest(kernel_image=self.image, lab_shell=False, rng=True, volume_disk=disk) as guest:
                    inventory = self.inventory(guest)
                    self.assertCountEqual(
                        [item[:3] for item in inventory],
                        [(1, "network", "compiled"), (2, "block", "compiled"), (2, "block", "compiled"),
                         (2, "block", "compiled"), (4, "rng", "compiled"), (5, "unknown", "none"),
                         (18, "keyboard", "none"), (18, "mouse", "none")],
                    )
                    names = {kind: name for device_id, kind, _, name in inventory if device_id == 18}
                    self.assertIn("keyboard", (names["keyboard"] or "").lower())
                    self.assertIn("mouse", (names["mouse"] or "").lower())
                    self.check_network(guest)


if __name__ == "__main__":
    unittest.main()
