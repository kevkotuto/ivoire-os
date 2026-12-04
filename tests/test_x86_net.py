"""Vérifie la détection d'une carte virtio-net PCI au démarrage PC."""
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from tools import x86


class PcNetworkProbe(unittest.TestCase):
    def test_virtio_net_pci_detection(self):
        lld = x86.linker()
        output = None
        if x86.OUTPUT.parent.is_dir():
            x86.OUTPUT.mkdir(parents=True, exist_ok=True)
            output = x86.OUTPUT

        netdev = ["-netdev", "hubport,id=isolated,hubid=0"]
        virtio_net = "virtio-net-pci,disable-legacy=on,netdev=isolated"
        legacy = "virtio-net-pci,disable-modern=on,disable-legacy=off,netdev=isolated"
        scenarios = (
            ("sans carte", [], "absent"),
            ("virtio-net moderne", [*netdev, "-device", virtio_net], "present"),
            ("virtio-net hérité", [*netdev, "-device", legacy], "absent"),
            ("e1000 seule", [*netdev, "-device", "e1000,netdev=isolated"], "absent"),
            ("virtio-net derrière un pont", [
                "-device", "pci-bridge,id=bridge,chassis_nr=1",
                *netdev, "-device", virtio_net + ",bus=bridge",
            ], "present"),
            ("virtio-net en fonction PCI secondaire", [
                *netdev, "-netdev", "hubport,id=isolated_e1000,hubid=1",
                "-device", "e1000,netdev=isolated_e1000,addr=0x5.0,multifunction=on",
                "-device", virtio_net + ",addr=0x5.1",
            ], "present"),
        )
        with tempfile.TemporaryDirectory(dir=output, prefix="pc-net-") as directory:
            work = Path(directory)
            for bits, emulator, cpu in (
                (32, "i386", "qemu32,+pae,+nx"),
                (64, "x86_64", "qemu64,+pae,+nx"),
            ):
                qemu = shutil.which("qemu-system-" + emulator)
                self.assertIsNotNone(qemu, f"QEMU absent pour {emulator}")
                image = x86.build(bits, lld, output=work)
                for scenario, devices, result in scenarios:
                    with self.subTest(bits=bits, scenario=scenario):
                        run = subprocess.run([
                            *x86.machine(qemu, image, cpu), "-debugcon", "stdio",
                            "-device", "isa-debug-exit,iobase=0xf4,iosize=4", *devices,
                        ], capture_output=True, text=True, timeout=15)
                        self.assertEqual(run.returncode, 33, f"{run.stdout}{run.stderr}")
                        self.assertEqual(run.stdout.splitlines(), [
                            f"MODE {bits}", *x86.PROTECTIONS, f"PCI virtio-net {result}",
                        ])
