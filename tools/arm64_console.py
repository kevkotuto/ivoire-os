"""Strict boot transcript validation and bounded child-process ownership."""
import os
import re
import selectors
import subprocess
import time

LOT1_SCENARIOS = ("normal", "poison-bss", "missing-bss-clear", "test-panic", "test-trap")
FAULT_SCENARIOS = ("test-fault-write-text", "test-fault-write-rodata", "test-fault-exec-data",
                   "test-fault-wxn-exec", "test-fault-unmapped", "test-fault-null",
                   "test-fault-write-dtb", "test-fault-past-dtb", "test-fault-low-identity",
                   "test-fault-stack-guard", "test-fault-stack-top-guard")
LOT2_EXTRA = ("missing-mmu-enable", "witness-rodata-rw")
HIGH_SCENARIOS = ("missing-ttbr0-disable",)  # test-fault-low-identity lives in FAULT_SCENARIOS
IRQ_SCENARIOS = ("test-stack-overflow", "test-double-fault", "test-exception-stack-overflow", "test-fiq",
                 "missing-irq-mask", "missing-timer-enable", "missing-gic-enable")
PMM_SCENARIOS = ("missing-dtb-map", "missing-pmm-poison", "missing-double-free-check",
                 "missing-heap-poison", "missing-heap-double-free-check", "missing-vmm-guard")
THREAD_SCENARIOS = ("test-thread-stack-overflow", "test-mutex-relock")
SCENARIOS = (*LOT1_SCENARIOS, *FAULT_SCENARIOS, *LOT2_EXTRA, *IRQ_SCENARIOS, *PMM_SCENARIOS, *HIGH_SCENARIOS, *THREAD_SCENARIOS)
PMM_KEYS = ("dtb_size", "pmm_ram_base", "pmm_ram_end", "pmm_total_frames", "pmm_reserved_frames",
            "pmm_free_frames", "pmm_truncated_frames", "smp_cpus_expected", "smp_cpus_online", "smp_cpus_failed")
# QEMU completes the packed fixture (adds /chosen, patches memory for -m): 35570 bytes under 11.1.2.
EXPECTED_DTB_SIZE = 35570
# Exact, ordered list: a missing or renamed self-test is a failure, never a silent pass.
SELFTESTS = ("boot_tables", "fp_trapped", "low_half_unmapped", "direct_map", "dtb_header", "dtb_memory", "pmm_zone", "pmm_exhaustion", "pmm_basic", "pmm_alignment_and_range",
             "pmm_double_free", "pmm_foreign_free", "pmm_contiguous", "pmm_poison_after_free", "pmm_use_after_free",
             "pmm_fragmentation", "heap_basic", "heap_classes", "heap_large", "heap_no_leak", "heap_double_free",
             "heap_invalid_free", "heap_use_after_free", "heap_corrupt_link", "heap_realloc", "heap_reentrancy",
             "heap_fuzz", "heap_oom", "vmm_map_unmap", "vmm_descriptors", "vmm_stack_guards", "vmm_stack_isolation",
             "vmm_no_leak", "sched_init", "thread_yield_order", "thread_registers_preserved", "thread_exit_codes",
             "thread_stack_is_own_and_guarded", "thread_lifecycle_no_leak", "thread_table_exhaustion",
             "thread_second_joiner_refused", "thread_detached_reaped",
             "sched_preempts_busy_loop", "sched_fair_share", "sched_sleep", "sched_mutex_excludes", "sched_semaphore",
             "sched_wake_all", "sched_idle_runs", "sched_ticks_stop", "aspace_map_decode", "aspace_el0_permissions",
             "aspace_isolation", "aspace_no_leak", "aspace_asid_rollover", "blk_probe", "blk_read_pattern", "blk_write_readback", "blk_range_errors", "blk_device_error", "blk_two_devices", "blk_no_leak", "net_probe", "net_arp_round_trip", "net_bad_frames", "net_no_leak", "net_ping_gateway", "net_tcp_refused", "el0_syscall_exit", "el0_getpid_yield",
             "el0_enosys", "el0_regs_clean", "el0_sctlr", "el0_faults", "el0_pseudo_pan", "el0_data_isolation", "el0_no_leak", "el0_preempt",
             "elf_exit", "elf_data_bss", "elf_rodata_write_kills", "elf_refusals_leave_nothing", "elf_no_leak", "uaccess_oracle", "elf_oom_leaves_nothing", "icache_coherence",
             "sys_caps", "sys_no_console_no_output", "sys_write_bounds", "sys_brk",
             "sdk_println", "user_stack_overflow", "sys_spawn_wait", "fs_contract", "file_stream_contract", "tools_contract", "tools2_contract", "fs_persist_round_trip", "pipe_contract", "sys_sleep_try_wait", "sock_contract", "pipe_pipeline", "pipe_blocked_reader_killed", "sys_kill_and_park", "sys_spawn_quota", "sys_orphans_and_cycles", "smp_bringup", "smp_secondary_faults", "smp_console_stress", "smp_ipi", "klock_depths", "klock_nested_preempted", "console_masks_irqs")
# Needs the GICv2 timer interrupt: not run in the HVF profile (HVF emulates GICv3 only).
TICK_SELFTESTS = ("sched_preempts_busy_loop", "sched_fair_share", "sched_sleep", "sched_idle_runs", "sched_ticks_stop", "el0_preempt", "sys_sleep_try_wait", "klock_nested_preempted")
# Negative controls: exactly these self-tests must FAIL (and no others).
SELFTEST_FAILURES = {
    "missing-pmm-poison": {"pmm_poison_after_free", "pmm_use_after_free"},
    "missing-double-free-check": {"pmm_double_free"},
    "missing-heap-poison": {"heap_use_after_free"},
    "missing-heap-double-free-check": {"heap_double_free"},
    "missing-vmm-guard": {"vmm_stack_guards", "thread_stack_is_own_and_guarded"},
}
IRQ_KEYS = ("cntfrq", "gicd_ctlr", "gicc_ctlr", "gic_icfgr1", "irq_masked_seen", "irq_late_delivery",
            "irq_ticks", "irq_early", "daif_in_handler", "irq_frame_mismatch")
EXPECTED_TICKS = 10
EXPECTED_DAIF = 0x3c0  # D, A, I, F all masked inside the IRQ handler
# Observations of the pinned preset (QEMU 11.1.2, virt-11.1, cortex-a53, gic-version=2), refreshed on purpose.
EXPECTED_CNTFRQ = 62500000
EXPECTED_GIC = (1, 1)  # GICD_CTLR, GICC_CTLR read back after enabling
EXPECTED_ICFGR1 = 0  # PPIs 16..31 level-sensitive (observation: the field may be read-only)
# Negative controls: the exact (masked_seen, late_delivery, ticks, early, daif, gicd, gicc) they must show.
IRQ_FAILURES = {
    "missing-irq-mask": ("irq_failed", dict(irq_masked_seen=1, irq_late_delivery=0, irq_ticks=0, irq_early=0, daif_in_handler=EXPECTED_DAIF), None),
    "missing-timer-enable": ("timer_failed", dict(irq_masked_seen=0, irq_late_delivery=0, irq_ticks=0, irq_early=0, daif_in_handler=0), None),
    "missing-gic-enable": ("irq_failed", dict(irq_masked_seen=0, irq_late_delivery=0, irq_ticks=0, irq_early=0, daif_in_handler=0), (0, 0)),
}
POST_KEYS = ("mmfr0", "sctlr_post", "tcr_post", "ttbr0_post", "ttbr1_post", "vbar_post", "pc_high")
KERNEL_BASE = 0xFFFFFF8000000000
HIGH = lambda pa: KERNEL_BASE + pa  # direct map: virtual = KERNEL_BASE + physical
SCTLR_ENABLE = 0x81005  # M, C, I, WXN
ENTRY_SCTLR_MASK = 0x2081005  # M, C, I, WXN and EE must all be clear on entry
# Final TCR_EL1: T0SZ = T1SZ = 25, both halves walk (EPD0 = EPD1 = 0; TTBR0 holds the empty page until a user space is
# installed), WB/WA inner-shareable walks, TG0 4 KiB (0b00), TG1 4 KiB (0b10), IPS 40 bits. Same value as boot.S programs:
# the TTBR0 negative control is told apart by TTBR0 itself, not by TCR.
EXPECTED_TCR = 0x2B5193519
EXPECTED_TCR_EARLY = EXPECTED_TCR
EXPECTED_PARANGE = 0x2  # cortex-a53 under QEMU 11.1.2; pinned so host and guest cannot agree on a misread
# scenario -> (exception class, fault status, write flag or None, ELR symbol or None, FAR symbol or constant)
FAULTS = {
    "test-fault-write-text": (0x25, 0x0f, 1, "fault_store_site", "test_text_target"),
    "test-fault-write-rodata": (0x25, 0x0f, 1, "fault_store_site", "test_rodata_target"),
    "test-fault-exec-data": (0x21, 0x0f, None, "data_probe_a", "data_probe_a"),
    "test-fault-wxn-exec": (0x21, 0x0f, None, "wxn_probe", "wxn_probe"),
    # A hole in the TTBR1 tables, reached through the direct map: translation fault at level 1.
    "test-fault-unmapped": (0x25, 0x05, 0, "fault_load_site", HIGH(0x80000000)),
    # Low half: TTBR0 holds the empty page, so any low address is a translation fault at level 1.
    "test-fault-null": (0x25, 0x05, 0, "fault_load_site", 0),
    "test-fault-low-identity": (0x25, 0x05, 0, "fault_load_site", 0x40081000),
    # Thread-stack guards (first slot of the KSTACKS window: 16 KiB guard, 32 KiB stack, 16 KiB guard).
    # (the idle thread holds slot 0, so the first free slot is 1: low = base + 0x10000 + 0x4000)
    "test-fault-stack-guard": (0x25, 0x07, 1, "fault_store_site", HIGH(0x1_0000_0000 + 0x14000 - 8)),
    "test-fault-stack-top-guard": (0x25, 0x07, 1, "fault_store_site", HIGH(0x1_0000_0000 + 0x14000 + 0x8000)),
    "test-fault-write-dtb": (0x25, 0x0f, 1, "fault_store_site", HIGH(0x40000000)),   # DTB pages are read-only
    "test-fault-past-dtb": (0x25, 0x07, 0, "fault_load_site", HIGH(0x40009000)),     # first page after the blob
}
KEYS = ("current_el", "spsel", "sp", "sctlr", "bss_probe_a", "bss_probe_b", "data_probe_a", "data_probe_b",
        "uart_ibrd", "uart_fbrd", "uart_lcrh", "uart_cr", "uart_imsc", "uart_dmacr")
TERMINALS = (b"BOOT_OK", b"PANIC", b"EXCEPTION", b"NO_FAULT", b"DOUBLE_FAULT")


class CaptureError(ValueError):
    def __init__(self, message, result):
        super().__init__(message)
        self.result = result


def require(condition, message):
    if not condition:
        raise ValueError(message)


STRESS_LINE = re.compile(r"STRESS ([0-9a-f]) [0-9a-f]{2} \1{48}")


def validate_transcript(output, scenario, symbols, profile="tcg"):
    """`profile="hvf"`: real Apple silicon under HVF with no GICv2 phase; PARange and counter frequency are the host's."""
    require(scenario in SCENARIOS, "unknown scenario")
    text = output.decode("ascii").replace("\r\n", "\n")
    require(text.endswith("\n"), "incomplete console line")
    lines = text.split("\n")[:-1]
    # Lines of the console stress (every core printing at once): well-formed ones are the stress's own and are checked by the
    # test that ran it; a garbled one stays in the transcript and fails the usual sequence checks.
    lines = [line for line in lines if not STRESS_LINE.fullmatch(line)]
    require(len(lines) >= 18 and lines[0] == "BOOT_START", "missing boot start or observations")
    observations = {}
    for key, line in zip(KEYS, lines[1:15]):
        match = re.fullmatch(r"DIAG ([a-z_]+)=0x([0-9a-f]{16})", line)
        require(match is not None and match[1] == key, f"invalid diagnostic {key}")
        observations[key] = int(match[2], 16)
    require(observations["current_el"] == 4 and observations["spsel"] == 0, "kernel must run on SP_EL0 at EL1")
    sp = observations["sp"]
    require(symbols["__stack_bottom"] <= sp <= symbols["__stack_top"] and sp % 16 == 0, "invalid stack pointer")
    require(observations["sctlr"] & ENTRY_SCTLR_MASK == 0, "MMU/cache/WXN/big-endian state at entry")
    poison = 0xa5a5a5a5a5a5a5a5 if scenario == "missing-bss-clear" else 0
    require(observations["bss_probe_a"] == observations["bss_probe_b"] == poison, "BSS mismatch")
    expected = (0x1122334455667788, 0x8877665544332211, 13, 1, 0x60, 0x101, 0, 0)
    require(tuple(observations[key] for key in KEYS[6:]) == expected, "data/UART mismatch")
    tail = lines[15:]
    if scenario == "missing-bss-clear":
        # Entry contract failed: the MMU stage must not even start.
        require(tail == ["DIAG check_result=bss_failed", "DIAG panic_reason=boot_check_failed", "PANIC"],
                "incorrect or contradictory console sequence")
        return observations
    require(len(tail) >= len(POST_KEYS) + 2, "missing MMU observations")
    for key, line in zip(POST_KEYS, tail[:len(POST_KEYS)]):
        match = re.fullmatch(r"DIAG ([a-z_0-9]+)=0x([0-9a-f]{16})", line)
        require(match is not None and match[1] == key, f"invalid diagnostic {key}")
        observations[key] = int(match[2], 16)
    parange = observations["mmfr0"] & 0xf
    if profile == "tcg":
        require(parange == EXPECTED_PARANGE, "unexpected physical address range")
    else:
        require(1 <= parange <= 6, "implausible physical address range")
    require((observations["mmfr0"] >> 28) & 0xf == 0, "4 KiB granule not reported as supported")
    # In both negative controls the final regime is partly or wholly missing: the transitional TCR/tables remain.
    early = scenario in ("missing-ttbr0-disable", "missing-mmu-enable")
    not_installed = scenario == "missing-mmu-enable"
    # IPS follows the CPU's PARange (capped at 5) on real silicon; every other TCR field is pinned either way.
    ips = (EXPECTED_PARANGE if profile == "tcg" else min(parange, 5)) << 32
    expected_tcr = ((EXPECTED_TCR_EARLY if early else EXPECTED_TCR) & ~(7 << 32)) | ips
    require(observations["tcr_post"] == expected_tcr, "unexpected TCR_EL1")
    require(observations["ttbr1_post"] == symbols["boot_l1_high" if not_installed else "__pgtbl_start"] - KERNEL_BASE,
            "TTBR1_EL1 is not the verified final L1 table (the transitional one in the negative control)")
    require(observations["ttbr0_post"] == symbols["empty_ttbr0" if not early else "boot_l1_low"] - KERNEL_BASE,
            "TTBR0_EL1 is not the empty page (the transitional table in the negative control)")
    require(observations["vbar_post"] == symbols["__vectors"], "VBAR_EL1 is not the higher-half vector table")
    require(observations["pc_high"] == 1, "PC or SP not in the higher half")
    tail = tail[len(POST_KEYS):]
    if scenario == "missing-ttbr0-disable":
        # Everything else is as intended, but TTBR0 walks stayed enabled: the boot check refuses it.
        require(observations["sctlr_post"] & SCTLR_ENABLE == SCTLR_ENABLE, "negative control: MMU state")
        require(tail == ["DIAG check_result=mmu_failed", "DIAG panic_reason=boot_check_failed", "PANIC"],
                "incorrect or contradictory console sequence")
        return observations
    if scenario == "missing-mmu-enable":
        # boot.S already enabled M|C|I; only the final install (TTBR1 swap, WXN, TTBR0 retired) is skipped.
        require(observations["sctlr_post"] & SCTLR_ENABLE == SCTLR_ENABLE & ~(1 << 19), "negative control: WXN must be missing, M/C/I present")
        require(tail == ["DIAG check_result=mmu_failed", "DIAG panic_reason=boot_check_failed", "PANIC"],
                "incorrect or contradictory console sequence")
        return observations
    require(observations["sctlr_post"] & SCTLR_ENABLE == SCTLR_ENABLE, "MMU, caches or WXN not enabled")
    if profile == "tcg":
        require(len(tail) >= len(IRQ_KEYS) + 2, "missing interrupt observations")
        for key, line in zip(IRQ_KEYS, tail[:len(IRQ_KEYS)]):
            match = re.fullmatch(r"DIAG ([a-z_0-9]+)=0x([0-9a-f]{16})", line)
            require(match is not None and match[1] == key, f"invalid diagnostic {key}")
            observations[key] = int(match[2], 16)
        tail = tail[len(IRQ_KEYS):]
        require(observations["cntfrq"] == EXPECTED_CNTFRQ, "unexpected CNTFRQ_EL0")
    else:
        require(scenario not in IRQ_FAILURES and scenario != "test-fiq", "interrupt scenarios do not run without a GICv2")
    if profile == "tcg" and scenario in IRQ_FAILURES:
        failure, expected, gic = IRQ_FAILURES[scenario]
        for key, value in expected.items():
            require(observations[key] == value, f"negative control: unexpected {key}")
        if gic is not None:
            require((observations["gicd_ctlr"], observations["gicc_ctlr"]) == gic, "negative control: GIC state")
        require(tail == [f"DIAG check_result={failure}", "DIAG panic_reason=boot_check_failed", "PANIC"],
                "incorrect or contradictory console sequence")
        return observations
    if profile == "tcg":
        require((observations["gicd_ctlr"], observations["gicc_ctlr"]) == EXPECTED_GIC, "GIC not enabled as expected")
        require(observations["gic_icfgr1"] == EXPECTED_ICFGR1, "unexpected PPI configuration")
        require(observations["irq_masked_seen"] == 0, "interrupt delivered while masked")
        require(observations["irq_late_delivery"] == 1, "pending interrupt not delivered exactly once on unmask")
        require(observations["irq_ticks"] == EXPECTED_TICKS and observations["irq_early"] == 0, "tick count or early tick")
        require(observations["daif_in_handler"] == EXPECTED_DAIF, "IRQ handler did not run with DAIF masked")
        require(observations["irq_frame_mismatch"] == 0, "registers, NZCV or SP not preserved across an interrupt")
    if scenario == "missing-dtb-map":
        # The DTB pages are not mapped: the first read of the blob after the MMU is on must fault.
        require(len(tail) >= 6, "missing DTB size or exception block")
        match = re.fullmatch(r"DIAG dtb_size=0x([0-9a-f]{16})", tail[0])
        require(match is not None and int(match[1], 16) == EXPECTED_DTB_SIZE, "unexpected DTB size diagnostic")
        _, tail = exception_block(tail[1:], symbols, vector=0, ec=0x25, status=0x07, write=0, far=HIGH(0x40000000),
                                  elr_range=("__image_start", "__text_end"), stack="exc")
        require(tail == ["EXCEPTION"], "unmapped DTB read did not end in EXCEPTION")
        return observations
    require(len(tail) >= len(PMM_KEYS), "missing memory observations")
    for key, line in zip(PMM_KEYS, tail[:len(PMM_KEYS)]):
        match = re.fullmatch(r"DIAG ([a-z_0-9]+)=0x([0-9a-f]{16})", line)
        require(match is not None and match[1] == key, f"invalid diagnostic {key}")
        observations[key] = int(match[2], 16)
    tail = tail[len(PMM_KEYS):]
    require(observations["dtb_size"] == EXPECTED_DTB_SIZE, "unexpected DTB size")
    require(observations["pmm_ram_base"] == 0x40000000 and observations["pmm_ram_end"] == 0x48000000, "unexpected RAM zone")
    require(observations["pmm_total_frames"] == 32768 and observations["pmm_truncated_frames"] == 0, "unexpected frame count")
    require(observations["pmm_reserved_frames"] == (symbols["__image_end"] - KERNEL_BASE - 0x40000000) // 4096, "reserved frames do not match the image")
    require(observations["pmm_free_frames"] == observations["pmm_total_frames"] - observations["pmm_reserved_frames"], "free frames mismatch")
    # every core the device tree lists must be running, none may have failed (the number of cores comes from QEMU's -smp)
    require(observations["smp_cpus_expected"] >= 1 and observations["smp_cpus_online"] == observations["smp_cpus_expected"]
            and observations["smp_cpus_failed"] == 0, "not every processor came up")
    results = {}
    for name in (n for n in SELFTESTS if profile == "tcg" or n not in TICK_SELFTESTS):
        require(tail and tail[0] in (f"SELFTEST {name} PASS", f"SELFTEST {name} FAIL"), f"self-test {name} missing or out of order")
        results[name] = tail[0].endswith("PASS")
        tail = tail[1:]
    failing = {name for name, passed in results.items() if not passed}
    require(failing == SELFTEST_FAILURES.get(scenario, set()), f"unexpected self-test results: failing={sorted(failing)}")
    observations["selftests_failed"] = len(failing)
    if failing:
        require(tail == ["DIAG check_result=selftest_failed", "DIAG panic_reason=boot_check_failed", "PANIC"],
                "incorrect or contradictory console sequence")
        return observations
    require(tail[:2] == ["DIAG check_result=ok", "BOOT_CHECKS_OK"], "incorrect or contradictory console sequence")
    tail = tail[2:]
    if scenario == "test-panic":
        require(tail == ["DIAG panic_reason=deliberate", "PANIC"], "incorrect panic sequence")
    elif scenario == "test-trap":
        block, tail = exception_block(tail, symbols, vector=0, esr_exact=0xf2000042, elr=symbols["test_brk_site"],
                                      stack="exc")
        require(tail == ["EXCEPTION"], "trap did not end in EXCEPTION")
    elif scenario == "witness-rodata-rw":
        require(tail == ["DIAG fault_result=no_fault", "NO_FAULT"], "witness must reach the unprotected write")
    elif scenario in FAULTS:
        observations.update(validate_fault(tail, scenario, symbols))
    elif scenario == "test-mutex-relock":
        require(tail == ["DIAG panic_reason=mutex_relock", "PANIC"], "recursive lock was not fatal with its own reason")
    elif scenario == "test-thread-stack-overflow":
        # A thread (first free stack slot: 1, the idle thread holds 0) overflows into the guard below its stack.
        block, tail = exception_block(tail, symbols, vector=0, ec=0x25, status=0x07, write=1, elr=symbols["overflow_site"],
                                      far_range=(HIGH(0x1_0001_0000), HIGH(0x1_0001_4000)), stack="exc")
        require(tail == ["EXCEPTION"], "thread stack overflow did not end in EXCEPTION")
        observations.update({"thread_overflow_" + k: v for k, v in block.items()})
    elif scenario == "test-stack-overflow":
        block, tail = exception_block(tail, symbols, vector=0, ec=0x25, status=0x07, write=1,
                                      elr=symbols["overflow_site"], far_range=("__stack_guard", "__stack_bottom"), stack="exc")
        require(tail == ["EXCEPTION"], "stack overflow did not end in EXCEPTION")
        observations.update({"overflow_" + k: v for k, v in block.items()})
    elif scenario in ("test-double-fault", "test-exception-stack-overflow"):
        _, tail = exception_block(tail, symbols, vector=0, esr_exact=0xf2000042, elr=symbols["test_brk_site"], stack="exc")
        if scenario == "test-double-fault":
            block, tail = exception_block(tail, symbols, vector=4, ec=0x25, status=0x05, write=0,
                                          elr=symbols["fault_load_site"], far=0, stack="emerg")
        else:
            block, tail = exception_block(tail, symbols, vector=4, ec=0x25, status=0x07, write=1,
                                          elr=symbols["overflow_site"], far_range=("__exc_guard", "__exc_bottom"), stack="emerg")
        require(tail == ["DOUBLE_FAULT"], "nested fault did not end in DOUBLE_FAULT")
        observations.update({"nested_" + k: v for k, v in block.items()})
    elif scenario == "test-fiq":
        block, tail = exception_block(tail, symbols, vector=2, stack="exc", elr_range=("__image_start", "__text_end"))
        require(tail == ["EXCEPTION"], "FIQ did not end in EXCEPTION")
    else:
        require(tail == ["BOOT_OK"], "incorrect or contradictory console sequence")
    return observations


STACKS = {"exc": ("__exc_bottom", "__exc_top"), "emerg": ("__emerg_bottom", "__emerg_top")}


def exception_block(tail, symbols, *, vector, stack, ec=None, status=None, write=None, esr_exact=None,
                    elr=None, elr_range=None, far=None, far_range=None):
    """Parse `vector, esr, elr, far, sp` diagnostics and check them. Returns (values, remaining lines)."""
    require(not (tail and tail[0].startswith("DIAG fault_result=")), "protection missing: the access did not fault")
    require(len(tail) >= 5, "truncated exception block")
    values = {}
    for key, line in zip(("vector", "esr", "elr", "far", "sp"), tail[:5]):
        match = re.fullmatch(r"DIAG ([a-z]+)=0x([0-9a-f]{16})", line)
        require(match is not None and match[1] == key, f"invalid exception diagnostic {key}")
        values[key] = int(match[2], 16)
    require(values["vector"] == vector, f"fault taken through vector {values['vector']}, expected {vector}")
    esr = values["esr"]
    if esr_exact is not None:
        require(esr == esr_exact, "unexpected ESR")
    if ec is not None:
        require(esr >> 26 == ec, "unexpected exception class")
        require(esr >> 32 == 0 and (esr >> 25) & 1 == 1, "unexpected ESR upper bits or IL")
        # ISS bits 10:0 = FnV, EA, CM, S1PTW, WnR, FSC: a walk fault or external abort must not pass as a plain one.
        require(esr & 0x7ff == status | ((write or 0) << 6), "unexpected fault status, WnR or S1PTW/CM/EA/FnV flag")
    if elr is not None:
        require(values["elr"] == elr, "ELR is not the expected address")
    if elr_range is not None:
        require(symbols[elr_range[0]] <= values["elr"] < symbols[elr_range[1]], "ELR outside the expected range")
    if far is not None:
        require(values["far"] == far, "FAR is not the targeted address")
    if far_range is not None:
        low, high = (symbols[bound] if isinstance(bound, str) else bound for bound in far_range)
        require(low <= values["far"] < high, "FAR outside the guard page")
    low, high = (symbols[name] for name in STACKS[stack])
    require(low < values["sp"] <= high, f"exception handled outside the {stack} stack")
    return values, tail[5:]


def validate_fault(tail, scenario, symbols):
    """Lot 2 fault scenarios: exact exception class, status, write flag, ELR and FAR, handled on the exception stack."""
    ec, status, write, elr_symbol, far_target = FAULTS[scenario]
    far = symbols[far_target] if isinstance(far_target, str) else far_target
    elr = far if ec == 0x21 else symbols[elr_symbol]
    values, rest = exception_block(tail, symbols, vector=0, ec=ec, status=status, write=write, elr=elr, far=far, stack="exc")
    require(rest == ["EXCEPTION"], "fault scenario did not end in EXCEPTION")
    return {"fault_" + key: value for key, value in values.items()}


def capture(command, *, timeout=90, quiet=0.2, stop_timeout=2):
    """Capture until terminal + quiet window. Always reap exactly our child."""
    process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    selector = selectors.DefaultSelector()
    chunks = {"stdout": bytearray(), "stderr": bytearray()}
    terminal_at = None
    deadline = time.monotonic() + timeout
    failure = None
    try:
        for name, stream in (("stdout", process.stdout), ("stderr", process.stderr)):
            os.set_blocking(stream.fileno(), False)
            selector.register(stream, selectors.EVENT_READ, name)
        while True:
            now = time.monotonic()
            if process.poll() is not None:
                failure = "guest process exited spontaneously"
                break
            if now >= deadline:
                failure = "console timeout"
                break
            if terminal_at is not None and now >= terminal_at + quiet:
                break
            remaining = min(deadline - now, (terminal_at + quiet - now) if terminal_at is not None else 0.05)
            for key, _ in selector.select(max(0, remaining)):
                data = os.read(key.fileobj.fileno(), 4096)
                if not data:
                    selector.unregister(key.fileobj)
                    continue
                chunks[key.data].extend(data)
                if sum(map(len, chunks.values())) > 65536:
                    failure = "console output limit exceeded"
                    break
                # Only a complete terminal line starts the grace window.
                lines = bytes(chunks["stdout"]).replace(b"\r\n", b"\n").split(b"\n")[:-1]
                if terminal_at is None and any(line in TERMINALS for line in lines):
                    terminal_at = time.monotonic()
            if failure:
                break
        before_stop_stderr = bytes(chunks["stderr"])
    finally:
        if process.poll() is None:
            process.terminate()
        try:
            process.wait(timeout=stop_timeout)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        # Child is dead: drain bounded pipe contents and close every owned handle.
        for name, stream in (("stdout", process.stdout), ("stderr", process.stderr)):
            while True:
                try:
                    data = os.read(stream.fileno(), 4096)
                except BlockingIOError:
                    break  # a surviving descendant keeps the pipe open: take what is there
                if not data:
                    break
                if len(chunks[name]) + len(data) > 65536:
                    failure = "console output limit exceeded"
                    break
                chunks[name].extend(data)
            stream.close()
        selector.close()
    result = {"stdout": bytes(chunks["stdout"]), "stderr": bytes(chunks["stderr"]),
              "returncode": process.returncode, "host_stopped": True, "pid": process.pid}
    if failure:
        raise CaptureError(failure, result)
    if before_stop_stderr:
        raise CaptureError("guest stderr before host stop", result)
    # QEMU's intentional SIGTERM notification is the only allowed stderr.
    stderr = bytes(chunks["stderr"])
    if stderr:
        if re.fullmatch(rb"qemu-system-aarch64: terminating on signal 15 from pid [0-9]+(?: \([^\n]*\))?\n", stderr) is None:
            raise CaptureError("unexpected guest stderr", result)
    return result
