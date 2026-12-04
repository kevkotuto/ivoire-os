import os
from pathlib import Path
import signal
import struct
import subprocess
import sys
import tempfile
import unittest

from tools.arm64_console import (CaptureError, EXPECTED_CNTFRQ, EXPECTED_DAIF, EXPECTED_DTB_SIZE, EXPECTED_TCR,
                                 FAULT_SCENARIOS, FAULTS, IRQ_FAILURES, IRQ_KEYS, IRQ_SCENARIOS, KEYS, LOT1_SCENARIOS,
                                 PMM_KEYS, PMM_SCENARIOS, POST_KEYS, SCENARIOS, SELFTEST_FAILURES, SELFTESTS,
                                 EXPECTED_TCR_EARLY, HIGH, HIGH_SCENARIOS, KERNEL_BASE, capture, validate_transcript)
from tools.arm64_elf import ELF

# Geometry shared by the validator tests and the hand-built ELF fixture. Physical addresses; virtual = KERNEL_BASE + physical
# for everything except the boot page.
PA = dict(boot=0x40080000, text=0x40081000, text_end=0x40083000, rodata_end=0x40084000, data=0x40084000, bss=0x40085000,
          boot_tables=0x40086000, pgtbl=0x40089000, bss_end=0x40090000, stack_guard=0x40090000, stack_bottom=0x40091000,
          stack_top=0x400a1000, exc_guard=0x400a1000, exc_bottom=0x400a2000, exc_top=0x400a6000, emerg_top=0x400a7000)
SYMBOLS = {"__image_end": HIGH(PA["emerg_top"]), "__stack_guard": HIGH(PA["stack_guard"]), "__stack_bottom": HIGH(PA["stack_bottom"]),
           "__stack_top": HIGH(PA["stack_top"]), "__exc_guard": HIGH(PA["exc_guard"]), "__exc_bottom": HIGH(PA["exc_bottom"]),
           "__exc_top": HIGH(PA["exc_top"]), "__emerg_bottom": HIGH(PA["exc_top"]), "__emerg_top": HIGH(PA["emerg_top"]),
           "__image_start": HIGH(PA["boot"]), "__text_end": HIGH(PA["text_end"]), "__pgtbl_start": HIGH(PA["pgtbl"]),
           "boot_l1_low": HIGH(PA["boot_tables"]), "boot_l1_high": HIGH(PA["boot_tables"] + 0x1000),
           "empty_ttbr0": HIGH(PA["boot_tables"] + 0x2000), "__vectors": HIGH(PA["text"] + 0x800),
           "test_brk_site": HIGH(PA["text"] + 0xa00), "fault_store_site": HIGH(PA["text"] + 0xa10), "fault_load_site": HIGH(PA["text"] + 0xa20),
           "overflow_site": HIGH(PA["text"] + 0xc00), "test_text_target": HIGH(PA["text"] + 0xb00),
           "test_rodata_target": HIGH(PA["text_end"] + 8), "wxn_probe": HIGH(0x40087000 + 0x20000), "data_probe_a": HIGH(PA["data"])}
SCTLR_POST = 0xcd183d
EXC_SP, EMERG_SP = HIGH(PA["exc_top"] - 0x70), HIGH(PA["emerg_top"] - 0x70)


def esr(ec, status, write=0):
    return (ec << 26) | (1 << 25) | status | (write << 6)


def exc(vector, esr_value, elr, far, sp):
    return [f"DIAG vector=0x{vector:016x}", f"DIAG esr=0x{esr_value:016x}", f"DIAG elr=0x{elr:016x}",
            f"DIAG far=0x{far:016x}", f"DIAG sp=0x{sp:016x}"]


def transcript(scenario, symbols=SYMBOLS):
    poison = 0xa5a5a5a5a5a5a5a5 if scenario == "missing-bss-clear" else 0
    values = [4, 0, symbols["__stack_top"] - 0x100, 0x30d00800, poison, poison,
              0x1122334455667788, 0x8877665544332211, 13, 1, 0x60, 0x101, 0, 0]
    lines = ["BOOT_START"] + [f"DIAG {key}=0x{value:016x}" for key, value in zip(KEYS, values)]
    if scenario == "missing-bss-clear":
        lines += ["DIAG check_result=bss_failed", "DIAG panic_reason=boot_check_failed", "PANIC"]
        return ("\n".join(lines) + "\n").encode()
    early = scenario in ("missing-mmu-enable", "missing-ttbr0-disable")
    sctlr = SCTLR_POST & ~(1 << 19) if scenario == "missing-mmu-enable" else SCTLR_POST
    ttbr0 = symbols["boot_l1_low" if early else "empty_ttbr0"] - KERNEL_BASE
    ttbr1 = symbols["boot_l1_high" if scenario == "missing-mmu-enable" else "__pgtbl_start"] - KERNEL_BASE
    post = [0x1122, sctlr, EXPECTED_TCR_EARLY if early else EXPECTED_TCR, ttbr0, ttbr1, symbols["__vectors"], 1]
    lines += [f"DIAG {key}=0x{value:016x}" for key, value in zip(POST_KEYS, post)]
    if early:
        lines += ["DIAG check_result=mmu_failed", "DIAG panic_reason=boot_check_failed", "PANIC"]
        return ("\n".join(lines) + "\n").encode()
    irq = dict(cntfrq=EXPECTED_CNTFRQ, gicd_ctlr=1, gicc_ctlr=1, gic_icfgr1=0, irq_masked_seen=0, irq_late_delivery=1,
               irq_ticks=10, irq_early=0, daif_in_handler=EXPECTED_DAIF, irq_frame_mismatch=0)
    if scenario in IRQ_FAILURES:
        failure, expected, gic = IRQ_FAILURES[scenario]
        irq.update(expected)
        if gic is not None:
            irq.update(gicd_ctlr=gic[0], gicc_ctlr=gic[1])
    lines += [f"DIAG {key}=0x{irq[key]:016x}" for key in IRQ_KEYS]
    if scenario in IRQ_FAILURES:
        lines += [f"DIAG check_result={IRQ_FAILURES[scenario][0]}", "DIAG panic_reason=boot_check_failed", "PANIC"]
        return ("\n".join(lines) + "\n").encode()
    if scenario == "missing-dtb-map":
        lines += [f"DIAG dtb_size=0x{EXPECTED_DTB_SIZE:016x}"] + exc(0, esr(0x25, 0x07), symbols["__image_start"] + 0xd00, HIGH(0x40000000), EXC_SP) + ["EXCEPTION"]
        return ("\n".join(lines) + "\n").encode()
    reserved = (symbols["__image_end"] - KERNEL_BASE - 0x40000000) // 4096
    pmm = dict(dtb_size=EXPECTED_DTB_SIZE, pmm_ram_base=0x40000000, pmm_ram_end=0x48000000, pmm_total_frames=32768,
               pmm_reserved_frames=reserved, pmm_free_frames=32768 - reserved, pmm_truncated_frames=0,
               smp_cpus_expected=1, smp_cpus_online=1, smp_cpus_failed=0)
    lines += [f"DIAG {key}=0x{pmm[key]:016x}" for key in PMM_KEYS]
    failing = SELFTEST_FAILURES.get(scenario, set())
    lines += [f"SELFTEST {name} {'FAIL' if name in failing else 'PASS'}" for name in SELFTESTS]
    if failing:
        lines += ["DIAG check_result=selftest_failed", "DIAG panic_reason=boot_check_failed", "PANIC"]
        return ("\n".join(lines) + "\n").encode()
    lines += ["DIAG check_result=ok", "BOOT_CHECKS_OK"]
    if scenario == "test-panic":
        lines += ["DIAG panic_reason=deliberate", "PANIC"]
    elif scenario == "test-trap":
        lines += exc(0, 0xf2000042, symbols["test_brk_site"], 0, EXC_SP) + ["EXCEPTION"]
    elif scenario == "witness-rodata-rw":
        lines += ["DIAG fault_result=no_fault", "NO_FAULT"]
    elif scenario in FAULTS:
        ec, status, write, elr_symbol, far_target = FAULTS[scenario]
        far = symbols[far_target] if isinstance(far_target, str) else far_target
        elr = far if ec == 0x21 else symbols[elr_symbol]
        lines += exc(0, esr(ec, status, write or 0), elr, far, EXC_SP) + ["EXCEPTION"]
    elif scenario == "test-stack-overflow":
        lines += exc(0, esr(0x25, 0x07, 1), symbols["overflow_site"], symbols["__stack_guard"] + 0xfc0, EXC_SP) + ["EXCEPTION"]
    elif scenario == "test-mutex-relock":
        lines += ["DIAG panic_reason=mutex_relock", "PANIC"]
    elif scenario == "test-thread-stack-overflow":
        lines += exc(0, esr(0x25, 0x07, 1), symbols["overflow_site"], HIGH(0x1_0001_0000 + 0x3fc0), EXC_SP) + ["EXCEPTION"]
    elif scenario == "test-double-fault":
        lines += exc(0, 0xf2000042, symbols["test_brk_site"], 0, EXC_SP)
        lines += exc(4, esr(0x25, 0x05), symbols["fault_load_site"], 0, EMERG_SP) + ["DOUBLE_FAULT"]
    elif scenario == "test-exception-stack-overflow":
        lines += exc(0, 0xf2000042, symbols["test_brk_site"], 0, EXC_SP)
        lines += exc(4, esr(0x25, 0x07, 1), symbols["overflow_site"], symbols["__exc_guard"] + 0xfd0, EMERG_SP) + ["DOUBLE_FAULT"]
    elif scenario == "test-fiq":
        lines += exc(2, 0, symbols["__image_start"] + 0x1c10, 0, EXC_SP) + ["EXCEPTION"]
    else:
        lines += ["BOOT_OK"]
    return ("\n".join(lines) + "\n").encode()


def child(data=b"", suffix="time.sleep(30)"):
    script = "import sys,time,signal; " + "sys.stdout.buffer.write(" + repr(data) + "); sys.stdout.flush(); " + suffix
    return [sys.executable, "-c", script]


def fixture_elf():
    """Hand-built ELF fixture, not guest code and never used by the boot matrix. Higher-half layout: the boot page is
    linked at its physical address, every other section at KERNEL_BASE + its physical address."""
    boot, text, rodata, data = PA["boot"], PA["text"], PA["text_end"], PA["data"]
    bss, boot_tables, tables = PA["bss"], PA["boot_tables"], PA["pgtbl"]
    stack_guard, stack = PA["stack_guard"], PA["stack_bottom"]
    exc_guard, exc, emerg, end = PA["exc_guard"], PA["exc_bottom"], PA["exc_top"], PA["emerg_top"]
    v = lambda pa: KERNEL_BASE + pa
    # (value, size, section index, info). Section indices: 1 .text.boot, 2 .text, 3 .rodata, 4 .data, 5 .bss, 6 .stack, 7 .exc_stack
    labels = {
        "_start": (boot, 0, 1, 0), "__boot_start": (boot, 0, 1, 0), "__boot_end": (boot + 0x100, 0, 1, 0),
        "boot_halt": (boot + 0x80, 0, 1, 2), "ttbr1_switch": (boot + 0xc0, 0, 1, 2), "__kernel_base": (KERNEL_BASE, 0, 0xfff1, 0),
        "__image_start": (v(boot), 0, 2, 0), "__image_end": (v(end), 0, 7, 0), "__data_start": (v(data), 0, 4, 0),
        "__data_end": (v(data + 40), 0, 4, 0), "__bss_start": (v(bss), 0, 5, 0), "__bss_end": (v(PA["bss_end"]), 0, 5, 0),
        "__stack_guard": (v(stack_guard), 0, 6, 0), "__stack_bottom": (v(stack), 0, 6, 0), "__stack_top": (v(exc_guard), 0, 6, 0),
        "__exc_guard": (v(exc_guard), 0, 7, 0), "__exc_bottom": (v(exc), 0, 7, 0), "__exc_top": (v(emerg), 0, 7, 0),
        "__emerg_bottom": (v(emerg), 0, 7, 0), "__emerg_top": (v(end), 0, 7, 0),
        "__vectors": (v(text + 0x800), 0, 2, 0), "__vectors_end": (v(text + 0x1000), 0, 2, 0),
        "__text_end": (v(rodata), 0, 2, 0), "__rodata_end": (v(data), 0, 3, 0),
        "__boot_pgtbl_start": (v(boot_tables), 0, 5, 0), "__boot_pgtbl_end": (v(tables), 0, 5, 0),
        "boot_l1_low": (v(boot_tables), 4096, 5, 1), "boot_l1_high": (v(boot_tables + 0x1000), 4096, 5, 1),
        "empty_ttbr0": (v(boot_tables + 0x2000), 4096, 5, 1), "boot_sctlr": (v(bss + 16), 8, 5, 1),
        "__pgtbl_start": (v(tables), 0, 5, 0), "__pgtbl_end": (v(PA["bss_end"]), 0, 5, 0), "PGTBL": (v(tables), 28672, 5, 1),
        "bss_probe_a": (v(bss), 8, 5, 1), "bss_probe_b": (v(bss + 8), 8, 5, 1),
        "data_probe_a": (v(data), 8, 4, 1), "data_probe_b": (v(data + 8), 8, 4, 1),
        "fatal_state": (v(data + 16), 8, 4, 1), "console_state": (v(data + 24), 8, 4, 1), "double_state": (v(data + 32), 8, 4, 1),
    }
    strings = bytearray(b"\0")
    symtab = bytearray(24)
    for label, (address, size, index, info) in labels.items():
        offset = len(strings)
        strings += label.encode() + b"\0"
        symtab += struct.pack("<IBBHQQ", offset, info | 16 if info < 16 else info, 0, index, address, size)
    names = bytearray(b"\0")
    offsets = {}
    for name in (".text.boot", ".text", ".rodata", ".data", ".bss", ".stack", ".exc_stack", ".symtab", ".strtab", ".shstrtab"):
        offsets[name] = len(names)
        names += name.encode() + b"\0"
    image = bytearray(0x7000)
    image[:64] = struct.pack("<16sHHIQQQIHHHHHH", b"\x7fELF\x02\x01\x01" + b"\0" * 9,
                            2, 183, 1, boot, 64, 0x6000, 0, 64, 56, 4, 64, 11, 10)
    segments = [(1, 5, 0x1000, boot, boot, 0x100, 0x100, 4096),
                (1, 5, 0x2000, v(text), text, 0x1010, 0x1010, 4096),
                (1, 4, 0x4000, v(rodata), rodata, 16, 16, 4096),
                (1, 6, 0x5000, v(data), data, 40, end - data, 4096)]
    for index, segment in enumerate(segments):
        struct.pack_into("<IIQQQQQQ", image, 64 + index * 56, *segment)
    struct.pack_into("<QQQQQ", image, 0x5000, 0x1122334455667788, 0x8877665544332211, 0x51afe001, 0xc0110001, 0x51afe001)
    image[0x5100:0x5100 + len(symtab)] = symtab
    image[0x5800:0x5800 + len(strings)] = strings
    image[0x5e00:0x5e00 + len(names)] = names
    sections = [(0,) * 10,
                (offsets[".text.boot"], 1, 6, boot, 0x1000, 0x100, 0, 0, 16, 0),
                (offsets[".text"], 1, 6, v(text), 0x2000, 0x1010, 0, 0, 16, 0),
                (offsets[".rodata"], 1, 0x32, v(rodata), 0x4000, 16, 0, 0, 16, 0),
                (offsets[".data"], 1, 0x200003, v(data), 0x5000, 40, 0, 0, 8, 0),
                (offsets[".bss"], 8, 0x200003, v(bss), 0x5028, PA["bss_end"] - bss, 0, 0, 4096, 0),
                (offsets[".stack"], 8, 3, v(stack_guard), 0x5028, exc_guard - stack_guard, 0, 0, 4096, 0),
                (offsets[".exc_stack"], 8, 3, v(exc_guard), 0x5028, end - exc_guard, 0, 0, 4096, 0),
                (offsets[".symtab"], 2, 0, 0, 0x5100, len(symtab), 9, 1, 8, 24),
                (offsets[".strtab"], 3, 0, 0, 0x5800, len(strings), 0, 0, 1, 0),
                (offsets[".shstrtab"], 3, 0, 0, 0x5e00, len(names), 0, 0, 1, 0)]
    for index, section in enumerate(sections):
        struct.pack_into("<IIQQQQIIQQ", image, 0x6000 + index * 64, *section)
    return image


class ConsoleTests(unittest.TestCase):
    def test_all_scenarios_and_crlf(self):
        for scenario in SCENARIOS:
            for data in (transcript(scenario), transcript(scenario).replace(b"\n", b"\r\n")):
                self.assertEqual(validate_transcript(data, scenario, SYMBOLS)["current_el"], 4)

    def test_corrupt_observations_and_sequences(self):
        valid = transcript("normal")
        corruptions = [valid[:-1], valid + b"PANIC\n", valid.replace(b"BOOT_OK\n", b"DIAG panic: BOOT_OK\n"),
                       valid.replace(b"spsel=0x0000000000000000", b"spsel=0x0000000000000001"),
                       valid.replace(b"bss_probe_a=0x0000000000000000", b"bss_probe_a=0x0000000000000001"),
                       valid.replace(b"sctlr=0x0000000030d00800", b"sctlr=0x0000000030d00801"),
                       valid.replace(b"BOOT_START", b"prefix BOOT_START"), valid.replace(b"DIAG sp=", b"DIAG unknown="),
                       valid.replace(b"BOOT_CHECKS_OK\n", b"BOOT_CHECKS_OK\nBOOT_CHECKS_OK\n")]
        for data in corruptions:
            with self.assertRaises(ValueError):
                validate_transcript(data, "normal", SYMBOLS)
        with self.assertRaises(ValueError):
            validate_transcript(transcript("test-trap").replace(b"f2000042", b"f2000043"), "test-trap", SYMBOLS)
        with self.assertRaises(ValueError):
            validate_transcript(transcript("missing-bss-clear"), "normal", SYMBOLS)

    def test_capture_owns_and_reaps_process(self):
        result = capture(child(transcript("normal")), timeout=2, quiet=0.03)
        validate_transcript(result["stdout"], "normal", SYMBOLS)
        self.assertTrue(result["host_stopped"])
        with self.assertRaises(ProcessLookupError):
            os.kill(result["pid"], 0)

    def test_capture_times_out_partial_and_substring(self):
        for data in (b"", b"BOOT_OK", b"DIAG panic: BOOT_OK\n"):
            with self.assertRaises(CaptureError) as context:
                capture(child(data), timeout=0.2, quiet=0.03)
            self.assertIn("timeout", str(context.exception))
            with self.assertRaises(ProcessLookupError):
                os.kill(context.exception.result["pid"], 0)

    def test_late_contradiction_is_captured(self):
        result = capture(child(transcript("normal"), "time.sleep(0.02); print('PANIC',flush=True); time.sleep(30)"), timeout=2, quiet=0.1)
        with self.assertRaises(ValueError):
            validate_transcript(result["stdout"], "normal", SYMBOLS)

    def test_force_kill_and_spontaneous_exit(self):
        script = "import signal,sys,time; signal.signal(signal.SIGTERM,signal.SIG_IGN); sys.stdout.buffer.write(" + repr(transcript("normal")) + "); sys.stdout.flush(); time.sleep(30)"
        result = capture([sys.executable, "-c", script], timeout=2, quiet=0.03, stop_timeout=0.03)
        self.assertEqual(result["returncode"], -signal.SIGKILL)
        with self.assertRaises(CaptureError):
            capture(child(b"", "sys.exit(1)"), timeout=2)

    def test_stderr_and_output_limit(self):
        with self.assertRaises(CaptureError):
            capture(child(transcript("normal"), "sys.stderr.write('loader failed'); sys.stderr.flush(); time.sleep(30)"), timeout=2, quiet=0.03)
        with self.assertRaises(CaptureError) as context:
            capture(child(b"X" * 70000), timeout=2)
        self.assertIn("output limit", str(context.exception))


class ELFTests(unittest.TestCase):
    def inspect(self, image):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "fixture.elf"
            path.write_bytes(image)
            return ELF(path).inspect("normal")

    def test_hand_built_static_elf(self):
        symbols = self.inspect(fixture_elf())
        self.assertEqual(symbols["__stack_top"] - symbols["__stack_bottom"], 65536)

    def test_invalid_elf_headers_segments_and_data(self):
        for offset, format, value in ((18, "H", 62), (24, "Q", 0), (64 + 4, "I", 7),
                                      (64 + 24, "Q", 0x50000000), (0x5000, "Q", 0),
                                      (0x6000 + 5 * 64 + 4, "I", 1)):
            image = fixture_elf()
            struct.pack_into("<" + format, image, offset, value)
            with self.assertRaises(ValueError):
                self.inspect(image)
        with self.assertRaises(ValueError):
            self.inspect(fixture_elf()[:63])

    def test_qemu_version_exact(self):
        from tools.arm64 import qemu_version_ok
        for text, ok in (("QEMU emulator version 11.1.2\nx", True),
                         ("QEMU emulator version 11.1.2 (Debian 1:11)\nx", True),
                         ("QEMU emulator version 11.1.20\nx", False),
                         ("QEMU emulator version 11.1.2-rc1\nx", False),
                         ("QEMU emulator version 11.1.1\nx", False)):
            self.assertEqual(qemu_version_ok(text), ok, text)


class FaultTests(unittest.TestCase):
    def reject(self, scenario, old, new, count=1):
        data = transcript(scenario)
        self.assertIn(old, data, f"fixture does not contain {old!r}")
        with self.assertRaises(ValueError, msg=f"{scenario}: {old!r} -> {new!r}"):
            validate_transcript(data.replace(old, new, count), scenario, SYMBOLS)

    def test_each_fault_scenario_rejects_wrong_syndromes(self):
        for scenario in FAULT_SCENARIOS:
            ec, status, write, elr_symbol, far_target = FAULTS[scenario]
            esr = (ec << 26) | (1 << 25) | status | ((write or 0) << 6)
            old = f"DIAG esr=0x{esr:016x}".encode()
            other_class = 0x21 if ec == 0x25 else 0x25
            self.reject(scenario, old, f"DIAG esr=0x{(other_class << 26 | 1 << 25 | status | ((write or 0) << 6)):016x}".encode())
            self.reject(scenario, old, f"DIAG esr=0x{esr ^ 1:016x}".encode())      # wrong status code
            self.reject(scenario, old, f"DIAG esr=0x{esr ^ (1 << 25):016x}".encode())  # IL clear
            self.reject(scenario, old, f"DIAG esr=0x{esr | 1 << 32:016x}".encode())  # upper bits
            if write is not None:
                self.reject(scenario, old, f"DIAG esr=0x{esr ^ (1 << 6):016x}".encode())  # WnR flipped
            for bit in (7, 8, 9, 10):  # S1PTW, CM, EA, FnV: a walk fault or external abort must not pass
                self.reject(scenario, old, f"DIAG esr=0x{esr | (1 << bit):016x}".encode())
            self.reject(scenario, b"DIAG vector=0x0000000000000000", b"DIAG vector=0x0000000000000004")
            self.reject(scenario, b"EXCEPTION", b"BOOT_OK")
            self.reject(scenario, b"DIAG far=", b"DIAG far=0x0000000000000001\nDIAG far=")
            far = SYMBOLS[far_target] if isinstance(far_target, str) else far_target
            self.reject(scenario, f"DIAG far=0x{far:016x}".encode(), f"DIAG far=0x{far + 8:016x}".encode())
            elr = far if ec == 0x21 else SYMBOLS[elr_symbol]
            self.reject(scenario, f"DIAG elr=0x{elr:016x}".encode(), f"DIAG elr=0x{elr + 4:016x}".encode())

    def test_fault_scenario_seeing_no_fault_is_rejected(self):
        for scenario in FAULT_SCENARIOS:
            data = transcript("witness-rodata-rw")
            with self.assertRaises(ValueError, msg=scenario):
                validate_transcript(data, scenario, SYMBOLS)

    def test_witness_must_not_fault(self):
        with self.assertRaises(ValueError):
            validate_transcript(transcript("test-fault-write-rodata"), "witness-rodata-rw", SYMBOLS)

    def test_mmu_observations_are_pinned(self):
        valid = transcript("normal")
        for old, new in ((f"sctlr_post=0x{SCTLR_POST:016x}", f"sctlr_post=0x{SCTLR_POST & ~(1 << 19):016x}"),   # WXN off
                         (f"sctlr_post=0x{SCTLR_POST:016x}", f"sctlr_post=0x{SCTLR_POST & ~4:016x}"),            # C off
                         (f"sctlr_post=0x{SCTLR_POST:016x}", f"sctlr_post=0x{SCTLR_POST & ~(1 << 12):016x}"),    # I off
                         (f"sctlr_post=0x{SCTLR_POST:016x}", f"sctlr_post=0x{SCTLR_POST & ~1:016x}"),            # M off
                         (f"tcr_post=0x{EXPECTED_TCR:016x}", f"tcr_post=0x{EXPECTED_TCR ^ 1:016x}"),
                         (f"ttbr0_post=0x{SYMBOLS['empty_ttbr0'] - KERNEL_BASE:016x}", f"ttbr0_post=0x{SYMBOLS['boot_l1_low'] - KERNEL_BASE:016x}"),
                         (f"ttbr1_post=0x{SYMBOLS['__pgtbl_start'] - KERNEL_BASE:016x}", f"ttbr1_post=0x{SYMBOLS['boot_l1_high'] - KERNEL_BASE:016x}"),
                         (f"vbar_post=0x{SYMBOLS['__vectors']:016x}", f"vbar_post=0x{SYMBOLS['__vectors'] - KERNEL_BASE:016x}"),   # low vectors
                         ("pc_high=0x0000000000000001", "pc_high=0x0000000000000000"),
                         ("mmfr0=0x0000000000001122", "mmfr0=0x0000000000001123"),                               # PARange 3
                         ("mmfr0=0x0000000000001122", "mmfr0=0x00000000f0001122")):                              # TGran4 unsupported
            with self.assertRaises(ValueError, msg=new):
                validate_transcript(valid.replace(old.encode(), new.encode()), "normal", SYMBOLS)
        for key in POST_KEYS:  # every MMU diagnostic is mandatory
            line = next(l for l in valid.decode().split("\n") if l.startswith(f"DIAG {key}="))
            with self.assertRaises(ValueError, msg=key):
                validate_transcript(valid.replace((line + "\n").encode(), b""), "normal", SYMBOLS)

    def test_entry_contract_covers_wxn_and_endianness(self):
        valid = transcript("normal")
        for bit in (0, 2, 12, 19, 25):  # M, C, I, WXN, EE must all be clear on entry
            with self.assertRaises(ValueError, msg=bit):
                validate_transcript(valid.replace(b"sctlr=0x0000000030d00800", f"sctlr=0x{0x30d00800 | 1 << bit:016x}".encode()),
                                    "normal", SYMBOLS)

    def test_negative_controls_need_their_exact_failure(self):
        with self.assertRaises(ValueError):  # the MMU-off control must really have M/C/I/WXN clear
            validate_transcript(transcript("normal"), "missing-mmu-enable", SYMBOLS)
        with self.assertRaises(ValueError):  # and must fail on mmu_failed, not succeed
            validate_transcript(transcript("missing-mmu-enable"), "normal", SYMBOLS)


class InterruptTests(unittest.TestCase):
    def reject(self, scenario, old, new, count=1):
        data = transcript(scenario)
        self.assertIn(old, data, f"fixture does not contain {old!r}")
        with self.assertRaises(ValueError, msg=f"{scenario}: {old!r} -> {new!r}"):
            validate_transcript(data.replace(old, new, count), scenario, SYMBOLS)

    def test_every_lot3_scenario_validates(self):
        for scenario in IRQ_SCENARIOS:
            validate_transcript(transcript(scenario), scenario, SYMBOLS)

    def test_normal_interrupt_observations_are_pinned(self):
        for old, new in ((b"irq_ticks=0x000000000000000a", b"irq_ticks=0x0000000000000009"),
                         (b"irq_ticks=0x000000000000000a", b"irq_ticks=0x000000000000000b"),
                         (b"irq_masked_seen=0x0000000000000000", b"irq_masked_seen=0x0000000000000001"),
                         (b"irq_late_delivery=0x0000000000000001", b"irq_late_delivery=0x0000000000000002"),
                         (b"irq_late_delivery=0x0000000000000001", b"irq_late_delivery=0x0000000000000000"),
                         (b"irq_early=0x0000000000000000", b"irq_early=0x0000000000000001"),
                         (b"daif_in_handler=0x00000000000003c0", b"daif_in_handler=0x0000000000000340"),  # I unmasked
                         (b"irq_frame_mismatch=0x0000000000000000", b"irq_frame_mismatch=0x0000000000000800"),  # x11 clobbered
                         (b"irq_frame_mismatch=0x0000000000000000", b"irq_frame_mismatch=0x0000000080000000"),  # SP changed
                         (b"irq_frame_mismatch=0x0000000000000000", b"irq_frame_mismatch=0x0000000000000001"),  # NZCV lost
                         (b"gicd_ctlr=0x0000000000000001", b"gicd_ctlr=0x0000000000000000"),
                         (b"gicc_ctlr=0x0000000000000001", b"gicc_ctlr=0x0000000000000009"),             # FIQEn set
                         (b"gic_icfgr1=0x0000000000000000", b"gic_icfgr1=0x0000000000000002"),
                         (f"cntfrq=0x{EXPECTED_CNTFRQ:016x}".encode(), f"cntfrq=0x{EXPECTED_CNTFRQ + 1:016x}".encode())):
            self.reject("normal", old, new)
        for key in IRQ_KEYS:  # every interrupt diagnostic is mandatory
            line = next(l for l in transcript("normal").decode().split("\n") if l.startswith(f"DIAG {key}="))
            self.reject("normal", (line + "\n").encode(), b"")

    def test_kernel_runs_on_sp_el0(self):
        self.reject("normal", b"spsel=0x0000000000000000", b"spsel=0x0000000000000001")

    def test_exceptions_must_be_handled_on_the_right_stack(self):
        for scenario, line_stack in (("test-stack-overflow", EXC_SP), ("test-fault-null", EXC_SP), ("test-trap", EXC_SP)):
            self.reject(scenario, f"DIAG sp=0x{line_stack:016x}".encode(), f"DIAG sp=0x{SYMBOLS['__stack_top'] - 0x100:016x}".encode())  # kernel stack
            self.reject(scenario, f"DIAG sp=0x{line_stack:016x}".encode(), f"DIAG sp=0x{SYMBOLS['__exc_top'] + 0x10:016x}".encode())     # emergency stack
        for scenario in ("test-double-fault", "test-exception-stack-overflow"):
            self.reject(scenario, f"DIAG sp=0x{EMERG_SP:016x}".encode(), f"DIAG sp=0x{EXC_SP:016x}".encode())  # nested fault on the exception stack

    def test_overflow_must_land_in_the_right_guard_page(self):
        guard = SYMBOLS["__stack_guard"]
        self.reject("test-stack-overflow", f"DIAG far=0x{guard + 0xfc0:016x}".encode(), f"DIAG far=0x{SYMBOLS['__stack_bottom']:016x}".encode())
        self.reject("test-stack-overflow", f"DIAG far=0x{guard + 0xfc0:016x}".encode(), f"DIAG far=0x{guard - 8:016x}".encode())
        exc_guard = SYMBOLS["__exc_guard"]
        self.reject("test-exception-stack-overflow", f"DIAG far=0x{exc_guard + 0xfd0:016x}".encode(), f"DIAG far=0x{guard + 0xfc0:016x}".encode())
        self.reject("test-stack-overflow", f"DIAG esr=0x{esr(0x25, 0x07, 1):016x}".encode(), f"DIAG esr=0x{esr(0x25, 0x0f, 1):016x}".encode())  # not a translation fault

    def test_nested_faults_need_vector_4_and_the_marker(self):
        for scenario in ("test-double-fault", "test-exception-stack-overflow"):
            self.reject(scenario, b"DOUBLE_FAULT", b"EXCEPTION")
            data = transcript(scenario)
            nested = data.replace(b"DIAG vector=0x0000000000000004", b"DIAG vector=0x0000000000000000")
            with self.assertRaises(ValueError):
                validate_transcript(nested, scenario, SYMBOLS)
        with self.assertRaises(ValueError):  # a single fault is not a double fault
            validate_transcript(transcript("test-trap").replace(b"EXCEPTION", b"DOUBLE_FAULT"), "test-double-fault", SYMBOLS)

    def test_fiq_goes_through_vector_2(self):
        self.reject("test-fiq", b"DIAG vector=0x0000000000000002", b"DIAG vector=0x0000000000000001")
        self.reject("test-fiq", b"DIAG vector=0x0000000000000002", b"DIAG vector=0x0000000000000000")

    def test_negative_controls_show_their_exact_failures(self):
        for scenario in ("missing-irq-mask", "missing-timer-enable", "missing-gic-enable"):
            with self.assertRaises(ValueError, msg=scenario):  # a healthy run is not the control
                validate_transcript(transcript("normal"), scenario, SYMBOLS)
            with self.assertRaises(ValueError, msg=scenario):  # and the control is not a healthy run
                validate_transcript(transcript(scenario), "normal", SYMBOLS)
        self.reject("missing-irq-mask", b"irq_masked_seen=0x0000000000000001", b"irq_masked_seen=0x0000000000000000")
        self.reject("missing-timer-enable", b"check_result=timer_failed", b"check_result=irq_failed")
        self.reject("missing-gic-enable", b"gicd_ctlr=0x0000000000000000", b"gicd_ctlr=0x0000000000000001")


class MemoryTests(unittest.TestCase):
    def reject(self, scenario, old, new, count=1):
        data = transcript(scenario)
        self.assertIn(old, data, f"fixture does not contain {old!r}")
        with self.assertRaises(ValueError, msg=f"{scenario}: {old!r} -> {new!r}"):
            validate_transcript(data.replace(old, new, count), scenario, SYMBOLS)

    def test_every_lot4_scenario_validates(self):
        for scenario in PMM_SCENARIOS:
            validate_transcript(transcript(scenario), scenario, SYMBOLS)

    def test_memory_observations_are_pinned_to_literals(self):
        reserved = (SYMBOLS["__image_end"] - KERNEL_BASE - 0x40000000) // 4096
        for old, new in ((f"dtb_size=0x{EXPECTED_DTB_SIZE:016x}", f"dtb_size=0x{EXPECTED_DTB_SIZE + 4:016x}"),
                         ("pmm_ram_base=0x0000000040000000", "pmm_ram_base=0x0000000040001000"),
                         ("pmm_ram_end=0x0000000048000000", "pmm_ram_end=0x0000000044000000"),
                         ("pmm_total_frames=0x0000000000008000", "pmm_total_frames=0x0000000000004000"),
                         (f"pmm_reserved_frames=0x{reserved:016x}", f"pmm_reserved_frames=0x{reserved - 1:016x}"),
                         (f"pmm_free_frames=0x{32768 - reserved:016x}", f"pmm_free_frames=0x{32768 - reserved + 1:016x}"),
                         ("pmm_truncated_frames=0x0000000000000000", "pmm_truncated_frames=0x0000000000000001")):
            self.reject("normal", old.encode(), new.encode())
        for key in PMM_KEYS:
            line = next(l for l in transcript("normal").decode().split("\n") if l.startswith(f"DIAG {key}="))
            self.reject("normal", (line + "\n").encode(), b"")

    def test_self_tests_must_be_exactly_the_expected_list(self):
        for name in SELFTESTS:
            self.reject("normal", f"SELFTEST {name} PASS\n".encode(), b"")                      # missing
            self.reject("normal", f"SELFTEST {name} PASS".encode(), f"SELFTEST {name} FAIL".encode())  # unexpected failure
            self.reject("normal", f"SELFTEST {name} PASS".encode(), f"SELFTEST {name}_x PASS".encode())  # renamed
        data = transcript("normal").decode().split("\n")
        first = data.index(f"SELFTEST {SELFTESTS[0]} PASS")
        data[first], data[first + 1] = data[first + 1], data[first]                                # out of order
        with self.assertRaises(ValueError):
            validate_transcript(("\n".join(data)).encode(), "normal", SYMBOLS)
        self.reject("normal", b"BOOT_OK", b"SELFTEST extra PASS\nBOOT_OK")

    def test_negative_controls_fail_exactly_their_own_tests(self):
        for scenario, failing in SELFTEST_FAILURES.items():
            validate_transcript(transcript(scenario), scenario, SYMBOLS)
            with self.assertRaises(ValueError):  # a healthy run is not the control
                validate_transcript(transcript("normal"), scenario, SYMBOLS)
            for name in SELFTESTS:               # one more or one fewer failure is rejected
                data = transcript(scenario).decode()
                flipped = data.replace(f"SELFTEST {name} PASS", f"SELFTEST {name} FAIL") if name not in failing else \
                    data.replace(f"SELFTEST {name} FAIL", f"SELFTEST {name} PASS")
                with self.assertRaises(ValueError, msg=f"{scenario}/{name}"):
                    validate_transcript(flipped.encode(), scenario, SYMBOLS)
            self.reject(scenario, b"check_result=selftest_failed", b"check_result=ok")

    def test_unmapped_dtb_must_fault_on_its_first_byte(self):
        self.reject("missing-dtb-map", f"DIAG far=0x{HIGH(0x40000000):016x}".encode(), f"DIAG far=0x{HIGH(0x40001000):016x}".encode())
        self.reject("missing-dtb-map", f"DIAG esr=0x{esr(0x25, 0x07):016x}".encode(), f"DIAG esr=0x{esr(0x25, 0x0f):016x}".encode())  # permission, not translation
        self.reject("missing-dtb-map", b"EXCEPTION", b"BOOT_OK")
        with self.assertRaises(ValueError):
            validate_transcript(transcript("normal"), "missing-dtb-map", SYMBOLS)


class HigherHalfTests(unittest.TestCase):
    def reject(self, scenario, old, new, count=1):
        data = transcript(scenario)
        self.assertIn(old, data, f"fixture does not contain {old!r}")
        with self.assertRaises(ValueError, msg=f"{scenario}: {old!r} -> {new!r}"):
            validate_transcript(data.replace(old, new, count), scenario, SYMBOLS)

    def test_new_scenarios_validate(self):
        for scenario in HIGH_SCENARIOS:
            validate_transcript(transcript(scenario), scenario, SYMBOLS)

    def test_low_half_faults_are_translation_faults_at_level_one(self):
        # TTBR0 is the empty page: a low address walks it and faults at level 1 (DFSC 0x05), like a hole in TTBR1.
        for scenario in ("test-fault-null", "test-fault-low-identity"):
            far = 0 if scenario == "test-fault-null" else 0x40081000
            for wrong in (0x04, 0x06, 0x07, 0x0f):
                self.reject(scenario, f"DIAG esr=0x{esr(0x25, 0x05):016x}".encode(), f"DIAG esr=0x{esr(0x25, wrong):016x}".encode())
            self.reject(scenario, f"DIAG far=0x{far:016x}".encode(), f"DIAG far=0x{HIGH(far):016x}".encode())  # high alias would be mapped

    def test_final_registers_are_pinned(self):
        valid = transcript("normal")
        for old, new in ((f"tcr_post=0x{EXPECTED_TCR:016x}", f"tcr_post=0x{EXPECTED_TCR | (1 << 7):016x}"),   # EPD0 set: user space cannot walk
                         (f"tcr_post=0x{EXPECTED_TCR:016x}", f"tcr_post=0x{EXPECTED_TCR ^ (1 << 30):016x}"),  # TG1
                         (f"tcr_post=0x{EXPECTED_TCR:016x}", f"tcr_post=0x{EXPECTED_TCR ^ (1 << 28):016x}"),  # SH1
                         (f"tcr_post=0x{EXPECTED_TCR:016x}", f"tcr_post=0x{EXPECTED_TCR ^ (1 << 24):016x}"),  # IRGN1
                         (f"tcr_post=0x{EXPECTED_TCR:016x}", f"tcr_post=0x{EXPECTED_TCR ^ (1 << 16):016x}")):  # T1SZ
            with self.assertRaises(ValueError, msg=new):
                validate_transcript(valid.replace(old.encode(), new.encode()), "normal", SYMBOLS)

    def test_negative_controls_show_which_part_of_the_final_regime_is_missing(self):
        for scenario in ("missing-mmu-enable", "missing-ttbr0-disable"):
            with self.assertRaises(ValueError, msg=scenario):  # a healthy run is not the control
                validate_transcript(transcript("normal"), scenario, SYMBOLS)
            with self.assertRaises(ValueError, msg=scenario):  # and the control is not a healthy run
                validate_transcript(transcript(scenario), "normal", SYMBOLS)
        # missing-mmu-enable: WXN missing and the transitional tables live; missing-ttbr0-disable: only TTBR0/EPD0.
        self.reject("missing-mmu-enable", f"sctlr_post=0x{SCTLR_POST & ~(1 << 19):016x}".encode(), f"sctlr_post=0x{SCTLR_POST:016x}".encode())
        self.reject("missing-ttbr0-disable", f"ttbr0_post=0x{SYMBOLS['boot_l1_low'] - KERNEL_BASE:016x}".encode(), f"ttbr0_post=0x{SYMBOLS['empty_ttbr0'] - KERNEL_BASE:016x}".encode())
        self.reject("missing-ttbr0-disable", b"check_result=mmu_failed", b"check_result=ok")


class RustModuleTests(unittest.TestCase):
    """The pure kernel modules carry their own `#[cfg(test)]` suites; run them here so `unittest` covers them."""

    def run_module(self, name):
        from tools.arm64 import ROOT, rust_tools
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / name
            compiler = rust_tools()["compiler"]
            subprocess.run([compiler, "--edition", "2024", "--test", str(ROOT / f"kernel/src/{name}.rs"), "-o", str(binary)],
                           check=True, capture_output=True)
            result = subprocess.run([str(binary)], cwd=ROOT, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("test result: ok", result.stdout)

    def test_fdt_parser(self):
        self.run_module("fdt")

    def test_frame_allocator(self):
        self.run_module("pmm")

    def test_kernel_heap(self):
        self.run_module("heap")

    def test_slot_map(self):
        self.run_module("slots")

    def test_scheduler_core(self):
        self.run_module("sched_core")

    def test_asid_allocator(self):
        self.run_module("asid")

    def test_elf_validator(self):
        self.run_module("elf")

    def test_capability_table(self):
        self.run_module("caps")

    def test_user_copy_walker(self):
        self.run_module("usercopy")

    def test_syscall_abi_decisions(self):
        self.run_module("sysabi")

    def test_process_table(self):
        self.run_module("procs")

    def test_pipes(self):
        self.run_module("pipes")

    def test_tmpfs(self):
        self.run_module("tmpfs")

    def test_virtqueue(self):
        self.run_module("virtq")


class UserProgramBuildTests(unittest.TestCase):
    def test_elf_checker_rejects_what_the_loader_would_refuse(self):
        import struct
        from tools.build_user import check_elf

        def elf(headers, etype=2, entry=0x400000):
            data = bytearray(64 + 56 * len(headers))
            data[:6] = b"\x7fELF\x02\x01"
            struct.pack_into("<HH", data, 16, etype, 183)
            struct.pack_into("<QQ", data, 24, entry, 64)
            struct.pack_into("<HH", data, 54, 56, len(headers))
            for i, (kind, flags, vaddr, memsz) in enumerate(headers):
                struct.pack_into("<IIQQQQQQ", data, 64 + 56 * i, kind, flags, 0, vaddr, 0, 0, memsz, 4096)
            return bytes(data)

        good = [(1, 5, 0x400000, 0x1000), (1, 6, 0x402000, 0x1000)]
        self.assertEqual(len(check_elf(elf(good))), 2)
        for bad, why in [([(1, 7, 0x400000, 0x1000)], "rwx"), ([(2, 4, 0, 0)] + good, "dynamic"), ([(7, 4, 0, 0)] + good, "tls"),
                         ([(0x6474e551, 7, 0, 0)] + good, "executable stack"), ([(1, 6, 0x400000, 0x1000)], "entry in data")]:
            with self.assertRaises(ValueError, msg=why):
                check_elf(elf(bad))
        with self.assertRaises(ValueError):
            check_elf(elf(good, etype=3))

    def test_build_is_reproducible_from_another_directory(self):
        import shutil
        from tools.build_user import build
        from tools.arm64 import ROOT
        with tempfile.TemporaryDirectory() as first, tempfile.TemporaryDirectory() as second:
            one = build(first)
            self.assertEqual(one, build(second))
            self.assertTrue(all(len(h) == 64 for h in one.values()))


class ElfInspectionTests(unittest.TestCase):
    def inspect_modified(self, scenario="normal", **patch):
        image = fixture_elf()
        for offset, fmt, value in patch.get("pokes", ()):
            struct.pack_into("<" + fmt, image, offset, value)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "fixture.elf"
            path.write_bytes(image)
            return ELF(path).inspect(scenario)

    def symbol_offset(self, name):
        image = fixture_elf()
        elf_path = None
        with tempfile.TemporaryDirectory() as directory:
            elf_path = Path(directory) / "f.elf"
            elf_path.write_bytes(image)
            elf = ELF(elf_path)
        # Symbol table sits at 0x5100: entry i is 24 bytes, value at +8.
        names = list(elf.symbols)
        return 0x5100 + 24 * (1 + names.index(name)) + 8

    def test_page_table_and_alignment_contracts(self):
        for name, value in (("__pgtbl_end", 0x40089000), ("__pgtbl_start", 0x40085010), ("__stack_guard", 0x4008b800),
                            ("__exc_bottom", 0x4009d800), ("__emerg_top", 0x400a2800), ("__exc_top", 0x400a1010),
                            ("__text_end", 0x40082010), ("__rodata_end", 0x40083010),
                            ("__stack_bottom", 0x4008c010), ("PGTBL", 0x40085000 + 4096)):
            with self.assertRaises(ValueError, msg=name):
                self.inspect_modified(pokes=[(self.symbol_offset(name), "Q", value)])

    def test_unexpected_fault_symbols_are_rejected_in_normal_builds(self):
        # Any scenario-specific symbol in a normal image would mean injected test code leaked into it.
        with self.assertRaises(ValueError):
            self.inspect_modified("test-fault-write-text")  # required symbols absent in the fixture


class HostDecoderTests(unittest.TestCase):
    """Tables built by the real Rust code, decoded by independent Python code."""

    @classmethod
    def setUpClass(cls):
        from tools.arm64 import ROOT, rust_tools
        cls.directory = tempfile.TemporaryDirectory()
        binary = Path(cls.directory.name) / "pagetable-tests"
        compiler = rust_tools()["compiler"]
        source = ROOT / "kernel/src/arch/aarch64/pagetable.rs"
        subprocess.run([compiler, "--edition", "2024", "--test", str(source), "-o", str(binary)], check=True, capture_output=True)
        environment = dict(os.environ, PAGETABLE_DUMP=str(Path(cls.directory.name) / "tables"))
        result = subprocess.run([str(binary)], env=environment, capture_output=True, text=True)
        assert result.returncode == 0, result.stdout + result.stderr
        cls.binary = binary
        for name in ("normal", "probe", "witness"):  # a silent no-op dump must never become a green cross-check
            assert (Path(cls.directory.name) / f"tables.{name}.bin").stat().st_size == 7 * 4096, name

    @classmethod
    def tearDownClass(cls):
        cls.directory.cleanup()

    def tables(self, name):
        from tools.arm64_mmu import read_tables
        return read_tables((Path(self.directory.name) / f"tables.{name}.bin").read_bytes())

    def check_layout(self, name, probe=None, rodata_writable=False, guards=(0x4008e000, 0x40092000), dtb_end=0x40002000):
        from tools.arm64_mmu import PAGE, RAM_BASE, RAM_END, UART, expected_permission, permission, translate
        base = 0x40100000  # arbitrary page-aligned location used by the Rust test dump
        tables = self.tables(name)
        text, rodata_end = (0x40080000, 0x40085000), 0x40086000
        for page in range(RAM_BASE, RAM_END, PAGE):
            expected = expected_permission(page, text, rodata_end, probe, rodata_writable, guards, dtb_end)
            result = translate(tables, base, KERNEL_BASE + page)
            self.assertEqual(translate(tables, base, page), ("fault", 1), f"identity alias of {hex(page)}")
            if expected is None:
                self.assertEqual(result[0], "fault", hex(page))
            else:
                self.assertEqual(result[0], "map", hex(page))
                self.assertEqual(result[1], page, hex(page))
                self.assertEqual(permission(result[2]), expected, hex(page))
        self.assertEqual(permission(translate(tables, base, KERNEL_BASE + UART)[2]), "device")
        from tools.arm64_mmu import GICC, GICD
        for device in (GICD, GICC):
            self.assertEqual(permission(translate(tables, base, KERNEL_BASE + device)[2]), "device")
        for address, level in ((0, 2), (0x80000000, 1), (1 << 39, 0), (UART - PAGE, 3), (RAM_END, 2), (GICD + PAGE, 3), (GICC + PAGE, 3)):
            result = translate(tables, base, KERNEL_BASE + address)
            self.assertEqual(result[0], "fault", hex(address))
        self.assertEqual(translate(tables, base, KERNEL_BASE + 0)[1], 2)
        self.assertEqual(translate(tables, base, KERNEL_BASE + 0x80000000)[1], 1)
        # Low half: empty TTBR0 page, level 1. Non-canonical addresses: no TTBR selected, level 0.
        for address in (0, 0x40081000):
            self.assertEqual(translate(tables, base, address), ("fault", 1), hex(address))
        for address in (0xFFFF_0000_0000_0000, 1 << 63, KERNEL_BASE - 4096, 1 << 39):
            self.assertEqual(translate(tables, base, address), ("fault", 0), hex(address))
        self.assertEqual(translate(tables, base, 0x40086000, ttbr0=True)[0], "map", "with TTBR0 live the identity view works")

    def test_normal_layout(self):
        self.check_layout("normal")

    def test_probe_layout(self):
        self.check_layout("probe", probe=0x40090000)

    def test_witness_layout(self):
        self.check_layout("witness", rodata_writable=True)

    def test_real_layouts_from_linked_images_match_independent_expectations(self):
        """Layout comes from the real linked ELFs, expectations from Python: not hard-coded numbers."""
        from tools.arm64 import build, rust_tools
        from tools.arm64_mmu import PAGE, RAM_BASE, RAM_END, expected_permission, permission, read_tables, translate
        tools = rust_tools()
        for scenario in ("normal", "test-fault-wxn-exec", "witness-rodata-rw"):
            _, symbols, _ = build("debug", scenario, tools)
            probe = symbols.get("wxn_probe", KERNEL_BASE) - KERNEL_BASE if "wxn_probe" in symbols else 0
            writable = scenario == "witness-rodata-rw"
            guards = (symbols["__stack_guard"] - KERNEL_BASE, symbols["__exc_guard"] - KERNEL_BASE)
            dtb_end = 0x40009000  # 35570 bytes of DTB round up to nine pages
            spec = f"{symbols['__text_end'] - KERNEL_BASE:x},{symbols['__rodata_end'] - KERNEL_BASE:x},{probe:x},{'rw' if writable else 'ro'},{dtb_end:x}," + ",".join(f"{g:x}" for g in guards)
            environment = dict(os.environ, PAGETABLE_DUMP=str(Path(self.directory.name) / "real"), PAGETABLE_LAYOUT=spec)
            result = subprocess.run([str(self.binary), "dump_real_layout"], env=environment, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            dump = Path(self.directory.name) / "real.real.bin"
            self.assertEqual(dump.stat().st_size, 7 * 4096)
            tables = read_tables(dump.read_bytes())
            text = (symbols["__image_start"] - KERNEL_BASE, symbols["__text_end"] - KERNEL_BASE)
            for page in range(RAM_BASE, RAM_END, PAGE):
                expected = expected_permission(page, text, symbols["__rodata_end"] - KERNEL_BASE, probe or None, writable, guards, dtb_end)
                found = translate(tables, 0x40100000, KERNEL_BASE + page)
                self.assertEqual(translate(tables, 0x40100000, page), ("fault", 1), f"identity alias {page:#x}")
                if expected is None:
                    self.assertEqual(found[0], "fault", f"{scenario} {page:#x}")
                else:
                    self.assertEqual((found[0], found[1], permission(found[2])), ("map", page, expected), f"{scenario} {page:#x}")
            dump.unlink()

    def test_decoder_rejects_malformed_descriptors(self):
        from tools.arm64_mmu import decode_descriptor, permission
        with self.assertRaises(ValueError):
            decode_descriptor((1 << 63) | 3 | 0x40100000, 1)  # NSTable/APTable bits on a table
        self.assertEqual(decode_descriptor(0b01, 3), ("invalid",))   # level 3 needs 0b11
        self.assertEqual(decode_descriptor(0b10, 2), ("invalid",))
        with self.assertRaises(ValueError):
            permission({"attr": 1, "ap": 0, "sh": 3, "af": 0, "pxn": 1, "uxn": 1})
        with self.assertRaises(ValueError):
            permission({"attr": 1, "ap": 1, "sh": 3, "af": 1, "pxn": 1, "uxn": 1})  # EL0-accessible: never produced


if __name__ == "__main__":
    unittest.main()
