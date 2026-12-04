"""End to end: the guest boots in server mode (init -> echod), the host talks to it through QEMU's user-mode network.

QEMU forwards 127.0.0.1:<port> on the host to the guest's TCP port 7. The guest runs the whole stack under test: virtio-net, the
IP stack, sockets as capabilities, `spawn`/`wait`, a process per connection, the budget refund when a handler ends.
"""
from contextlib import ExitStack
import hashlib
import os
import random
import shutil
import signal
import socket
import struct
import subprocess
import tempfile
import threading
import time
import unittest

from tests.server_harness import Guest


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


class ServerEcho(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.guest = Guest().__enter__()
        cls.port = cls.guest.ports["echo"]
        cls.process = cls.guest.process
        cls.log = cls.guest.log

    @classmethod
    def tearDownClass(cls):
        cls.guest.close()

    def connect(self, timeout=30):
        deadline = time.monotonic() + timeout
        while True:
            try:
                connection = socket.create_connection(("127.0.0.1", self.port), timeout=timeout)
                connection.settimeout(timeout)
                return connection
            except OSError:
                if time.monotonic() > deadline:
                    raise
                time.sleep(0.2)

    def exchange(self, data, chunk=4096):
        """Send `data`, half-close, read until the server closes; returns what came back."""
        with self.connect() as connection:
            def send():
                for at in range(0, len(data), chunk):
                    connection.sendall(data[at:at + chunk])
                connection.shutdown(socket.SHUT_WR)

            sender = threading.Thread(target=send)
            sender.start()
            received = bytearray()
            while True:
                part = connection.recv(65536)
                if not part:
                    break
                received += part
            sender.join()
            return bytes(received)

    def test_1_small_message(self):
        self.assertEqual(self.exchange(b"hello ivoire"), b"hello ivoire")

    def test_2_one_mebibyte_with_hash(self):
        data = random.Random(7).randbytes(1 << 20)
        back = self.exchange(data)
        self.assertEqual(len(back), len(data))
        self.assertEqual(hashlib.sha256(back).hexdigest(), hashlib.sha256(data).hexdigest())

    def test_3_a_hundred_sequential_connections(self):
        for index in range(100):
            message = f"connection {index} ".encode() * 5
            self.assertEqual(self.exchange(message), message, f"connection {index}")

    def test_4_parallel_connections(self):
        results = {}

        def worker(index):
            data = random.Random(index).randbytes(64 * 1024)
            results[index] = self.exchange(data) == data

        threads = [threading.Thread(target=worker, args=(i,)) for i in range(8)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join(timeout=120)
        self.assertEqual(results, {i: True for i in range(8)})

    def test_5_abrupt_clients_do_not_hurt_the_server(self):
        for _ in range(30):
            connection = socket.create_connection(("127.0.0.1", self.port), timeout=30)
            connection.sendall(b"partial")
            # SO_LINGER with a zero timeout: closing sends a RST instead of a FIN
            connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
            connection.close()
        self.assertEqual(self.exchange(b"still alive"), b"still alive")

    def test_6_the_guest_is_still_running(self):
        self.assertIsNone(self.process.poll())
        text = "".join(self.log)
        self.assertNotIn("PANIC", text)
        self.assertNotIn("INIT_EXITED", text)
        self.assertIn("init: echod started", text)
        self.assertIn("init: shd started", text)

    def test_7_accept_resumes_when_a_socket_slot_is_released(self):
        def expect_echo(connection, message):
            received = bytearray()
            while len(received) < len(message):
                part = connection.recv(len(message) - len(received))
                self.assertTrue(part, "the server closed before completing the echo")
                received.extend(part)
            self.assertEqual(received, message)

        before = self.guest.text().count("echod: listening on ")
        with ExitStack() as clients:
            first = None
            # The kernel has 32 socket slots. Echo and shell each own one listener.
            for index in range(30):
                connection = clients.enter_context(self.connect())
                message = f"held connection {index}".encode()
                connection.sendall(message)
                expect_echo(connection, message)
                if first is None:
                    first = connection

            pending = clients.enter_context(self.connect())
            message = b"accept after freeing a slot"
            pending.sendall(message)
            pending.settimeout(1)
            with self.assertRaises(socket.timeout):
                pending.recv(1)

            first.shutdown(socket.SHUT_WR)
            self.assertEqual(first.recv(1), b"")
            pending.settimeout(30)
            expect_echo(pending, message)
            self.assertEqual(self.guest.text().count("echod: listening on "), before)
            self.assertNotIn("echod: accept failed", self.guest.text())


if __name__ == "__main__":
    unittest.main()
