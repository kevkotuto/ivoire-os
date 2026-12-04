"""Check receive interrupt delivery and socket traffic on the ARM64 QEMU server."""

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import socket
from tempfile import TemporaryDirectory
from threading import Event
import unittest
from unittest.mock import patch

from tests import server_harness


class ServerNetIrq(unittest.TestCase):
    def expect_echo(self, connection, message):
        connection.sendall(message)
        reply = bytearray()
        while len(reply) < len(message):
            part = connection.recv(len(message) - len(reply))
            self.assertTrue(part, "the server closed before completing the echo")
            reply.extend(part)
        self.assertEqual(reply, message)

    def test_receive_irq_and_echo_during_a_large_transfer(self):
        launch = server_harness.vm_guard.command

        def virtio_irqs(trace):
            # The pinned QEMU virt fixture assigns 32 SPI inputs starting at GIC ID 48 to virtio-mmio.
            return [int(irq) for irq in re.findall(r"gic_acknowledge_irq[^\n]*acknowledged irq (\d+)", trace)
                    if 48 <= int(irq) < 80]

        with TemporaryDirectory(prefix="ivoire-net-irq-") as directory:
            trace = Path(directory) / "gic.log"

            def launch_with_irq_trace(qemu, options):
                return launch(qemu, [*options, "-trace", "enable=gic_acknowledge_irq", "-D", str(trace)])

            with patch.object(server_harness.vm_guard, "command", side_effect=launch_with_irq_trace), server_harness.Guest() as guest:
                address = ("127.0.0.1", guest.ports["echo"])
                before = len(virtio_irqs(trace.read_text()))
                with socket.create_connection(address, timeout=10) as connection:
                    self.expect_echo(connection, b"first packet after the server waits")
                self.assertGreater(len(virtio_irqs(trace.read_text())), before, guest.text()[-3500:])

                transfer_started = Event()

                def transfer():
                    with socket.create_connection(address, timeout=10) as bulk:
                        for index in range(64):
                            self.expect_echo(bulk, bytes([index]) * 16384)
                            if index == 0:
                                transfer_started.set()

                with ThreadPoolExecutor(max_workers=1) as executor:
                    bulk = executor.submit(transfer)
                    self.assertTrue(transfer_started.wait(timeout=10))
                    with socket.create_connection(address, timeout=10) as connection:
                        self.expect_echo(connection, b"independent connection")
                    bulk.result(timeout=30)
                self.assertNotIn("PANIC", guest.text())


if __name__ == "__main__":
    unittest.main()
