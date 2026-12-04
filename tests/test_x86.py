"""End-to-end PC boot and page protections, including unsupported CPU profiles."""
import unittest

from tools.x86 import main


class PcBoot(unittest.TestCase):
    def test_protections_and_cpu_requirements(self):
        main()
