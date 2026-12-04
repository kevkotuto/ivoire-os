"""Exercise the entropy syscall from EL0 without recording its output."""
import re
import unittest

from tests.server_harness import Guest
from tools.arm64 import build, rust_tools


class VirtioEntropy(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.image, _, _ = build("debug", "server", rust_tools(), extra=("test-rng",))

    def test_absent_full_and_device_short_reads(self):
        for options, expected in (({}, 0), ({"rng": True}, 256),
                                  ({"rng": True, "rng_max_bytes": 127}, 127)):
            with self.subTest(options=options):
                with Guest(kernel_image=self.image, lab_shell=False, **options) as guest:
                    match = re.search(r"^DIAG RNG_PROBE=0x([0-9a-f]+)$", guest.text(), re.MULTILINE)
                    self.assertIsNotNone(match, guest.text())
                    self.assertEqual(int(match[1], 16), expected, guest.text())


if __name__ == "__main__":
    unittest.main()
