"""A short soak: hundreds of echo connections and shell sessions (with programs run from them) must not leak anything in the guest.
`free` in the shell reports the kernel's own counters; they must come back to where they started."""
import random
import socket
import time
import unittest

from tests.server_harness import Guest
from tests.test_server_shell import Shell


def counters(shell):
    values = {}
    for line in shell.command("free").splitlines():
        parts = line.split()
        if len(parts) == 2 and parts[1].isdigit():
            values[parts[0]] = int(parts[1])
    return values


class Soak(unittest.TestCase):
    def test_nothing_leaks(self):
        with Guest() as guest:
            def session():
                shell = Shell(guest.ports["shell"])
                shell.read_until(b"Type help.\n")
                shell.read_until(b"$ ")
                return shell

            warm = session()
            for _ in range(3):  # warm every cache and slab before the baseline
                warm.command("run /bin/hello_exit")
            warm.close()
            time.sleep(3)
            probe = session()
            before = counters(probe)
            probe.close()
            rng = random.Random(1)
            for round in range(60):
                for _ in range(5):
                    data = rng.randbytes(rng.randrange(1, 3000))
                    with socket.create_connection(("127.0.0.1", guest.ports["echo"]), timeout=30) as echo:
                        echo.sendall(data)
                        echo.shutdown(socket.SHUT_WR)
                        got = b""
                        while len(got) < len(data):
                            part = echo.recv(65536)
                            if not part:
                                break
                            got += part
                        self.assertEqual(got, data)
                shell = session()
                shell.command(f"write tmp/r{round % 5} round {round}")
                shell.command("run /bin/hello_exit")
                shell.command("run /bin/hello_println")
                shell.close()
            time.sleep(40)  # let lingering closes finish (30 s) and every handler exit
            probe = session()
            after = counters(probe)
            probe.close()
            self.assertTrue(before and after, (before, after))
            # the probe sessions themselves are counted on both sides; allow a few frames of allocator slack, nothing proportional to the load
            self.assertLessEqual(before["free_frames"] - after["free_frames"], 80, (before, after))
            for key in ("threads", "processes", "pipes", "sockets"):
                self.assertLessEqual(after[key], before[key] + 1, (key, before, after))
            self.assertIsNone(guest.process.poll())
            self.assertNotIn("PANIC", guest.text())


if __name__ == "__main__":
    unittest.main()
