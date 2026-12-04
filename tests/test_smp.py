"""Secondary processors (lot 16a): boot the kernel with 2 and 4 cores under QEMU (single-threaded and multi-threaded TCG) and
check that every core the device tree lists comes up in its own stacks and translation regime (`smp_bringup` self-test, run by
the usual transcript validation), and that a one-core boot is unchanged."""
import re
import shutil
import unittest

from tools import vm_guard
from tools import arm64_console
from tools.arm64 import QEMU_OPTIONS, ROOT, build, rust_tools
from tools.arm64_console import capture, validate_transcript

FIXTURES = {1: ROOT / "tests/fixtures/virt-11.1.dtb", 2: ROOT / "tests/fixtures/virt-11.1-smp2.dtb", 4: ROOT / "tests/fixtures/virt-11.1-smp4.dtb"}


def options(cores, accel):
    given = list(QEMU_OPTIONS)
    given[given.index("-smp") + 1] = str(cores)
    given[given.index("-accel") + 1] = accel
    given[given.index("-dtb") + 1] = str(FIXTURES[cores])
    return given


class Smp(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.qemu = shutil.which("qemu-system-aarch64")
        cls.image, cls.symbols, _ = build("debug", "normal", rust_tools())

    def boot(self, cores, accel):
        result = capture(vm_guard.command(self.qemu, [*options(cores, accel), "-kernel", str(self.image)]))
        text = result["stdout"].decode(errors="replace") if isinstance(result["stdout"], bytes) else result["stdout"]
        # QEMU completes the packed tree: its size depends on the number of cores
        size = int(re.search(r"DIAG dtb_size=0x([0-9a-f]{16})", text)[1], 16)
        saved = arm64_console.EXPECTED_DTB_SIZE
        arm64_console.EXPECTED_DTB_SIZE = size
        try:
            observations = validate_transcript(result["stdout"], "normal", self.symbols)
        except ValueError as error:
            detail = "\n".join(line for line in text.splitlines() if line.startswith("DIAG smp_fault_"))
            if detail:
                raise ValueError(f"{error}\n{detail}") from error
            raise
        finally:
            arm64_console.EXPECTED_DTB_SIZE = saved
        return text, observations

    def test_one_core_is_unchanged(self):
        text, observations = self.boot(1, "tcg,thread=single")
        self.assertEqual((observations["smp_cpus_expected"], observations["smp_cpus_online"]), (1, 1))

    def test_four_cores_multithreaded(self):
        """The single boot the mutation run uses to judge a change to the start-up of secondary cores."""
        text, observations = self.boot(4, "tcg,thread=multi")
        self.assertEqual((observations["smp_cpus_expected"], observations["smp_cpus_online"], observations["smp_cpus_failed"]), (4, 4, 0))
        self.assertIn("SELFTEST smp_bringup PASS", text)
        self.assertIn("SELFTEST smp_secondary_faults PASS", text)
        self.assertIn("SELFTEST smp_console_stress PASS", text)
        # four cores printed 40 lines each at the same time: every line is whole and none is missing
        stress = [line for line in text.replace("\r", "").split("\n") if "STRESS" in line]
        self.assertEqual(len(stress), 4 * 40)
        for line in stress:
            self.assertRegex(line, r"^STRESS ([0-9a-f]) [0-9a-f]{2} \1{48}$")
        self.assertEqual({line[7] for line in stress}, {"0", "1", "2", "3"})

    def test_every_core_comes_up(self):
        for cores in (2, 4):
            for accel in ("tcg,thread=single", "tcg,thread=multi"):
                with self.subTest(cores=cores, accel=accel):
                    text, observations = self.boot(cores, accel)
                    self.assertEqual((observations["smp_cpus_expected"], observations["smp_cpus_online"], observations["smp_cpus_failed"]), (cores, cores, 0))
                    self.assertIn("SELFTEST smp_bringup PASS", text)


if __name__ == "__main__":
    unittest.main()
