"""A persisted MAC selects the real NIC; carrier loss and recovery move real TCP traffic."""
from pathlib import Path
import socket
import tempfile
import time
import unittest
from unittest.mock import patch

from tests import server_harness
from tests.server_harness import Guest, free_port
from tests.test_lecture import fixture_disk
from tools.arm64 import ROOT
from tools.bench_raspi4 import command, connect


class NetworkPriority(unittest.TestCase):
    def test_two_isolated_uplinks(self):
        second = free_port()
        mac = "52:54:00:22:33:44"
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as work, tempfile.TemporaryDirectory(dir="/tmp") as ipc:
            disk = Path(work) / "system.img"
            fixture_disk(disk, {"etc": {"network-uplink": bytes.fromhex(mac.replace(":", ""))}})
            qmp = Path(ipc) / "qmp"
            options = [opt.replace("user,id=net0", "user,id=net0,restrict=on").replace(
                "virtio-net-device,netdev=net0", "virtio-net-device,netdev=net0,id=first")
                for opt in server_harness.QEMU_OPTIONS]
            options.extend(["-netdev", f"user,id=net1,restrict=on,hostfwd=tcp:127.0.0.1:{second}-:7",
                            "-device", f"virtio-net-device,netdev=net1,id=second,mac={mac}",
                            "-qmp", f"unix:{qmp},server=on,wait=off"])
            with patch.object(server_harness, "QEMU_OPTIONS", options), Guest(fs_disk=disk) as guest:
                def echoed(port, expected, timeout):
                    deadline = time.monotonic() + timeout
                    while time.monotonic() < deadline:
                        try:
                            with socket.create_connection(("127.0.0.1", port), timeout=.8) as s:
                                s.sendall(expected)
                                s.shutdown(socket.SHUT_WR)
                                chunks = bytearray()
                                while data := s.recv(1024):
                                    chunks.extend(data)
                                if chunks == expected:
                                    return True
                        except OSError:
                            pass
                    return False

                with connect(qmp, guest.process) as control, control.makefile("rwb", buffering=0) as q:
                    q.readline()
                    command(q, "qmp_capabilities")
                    self.assertTrue(echoed(second, b"persisted mac", 12), guest.text())
                    self.assertFalse(echoed(guest.ports["echo"], b"inactive", .9))
                    command(q, "human-monitor-command", **{"command-line": "set_link second off"})
                    self.assertTrue(echoed(guest.ports["echo"], b"fallback", 12), guest.text())
                    command(q, "human-monitor-command", **{"command-line": "set_link second on"})
                    self.assertTrue(echoed(second, b"preferred restored", 12), guest.text())
