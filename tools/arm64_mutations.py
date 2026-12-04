"""Mutation check: deliberately break one protection at a time; the verification chain must reject it.

A surviving mutation means a scenario would pass without the protection it claims to test.
Sources are restored in a finally block. Run from a clean tree: python3 -m tools.arm64_mutations
"""
import json
import shutil
import sys

from tools import vm_guard
from .arm64 import QEMU_OPTIONS, ROOT, build, git_state, rust_tools
from .arm64_console import CaptureError, capture, validate_transcript

PAGETABLE = "kernel/src/arch/aarch64/pagetable.rs"
MMU = "kernel/src/arch/aarch64/mmu.rs"
IRQ = "kernel/src/irq.rs"
VECTORS = "kernel/src/arch/aarch64/vectors.S"
BOOT = "kernel/src/arch/aarch64/boot.S"
PMM = "kernel/src/pmm.rs"
KALLOC = "kernel/src/kalloc.rs"
FDT = "kernel/src/fdt.rs"
HEAP = "kernel/src/heap.rs"
VMM = "kernel/src/vmm.rs"
SLOTS = "kernel/src/slots.rs"
SCHED = "kernel/src/sched.rs"
SCORE = "kernel/src/sched_core.rs"
MAIN = "kernel/src/main.rs"
ASPACE = "kernel/src/aspace.rs"
PROCESS = "kernel/src/process.rs"
USERCOPY = "kernel/src/usercopy.rs"
UACCESS = "kernel/src/uaccess.rs"
LOADER = "kernel/src/loader.rs"
ELF = "kernel/src/elf.rs"
SHPARSE = "user/src/shparse.rs"
MUTATIONS = [
    # (name, file, old, new, scenario, required fragment of the rejection message or None for any)
    ("wxn-cleared-before-action", MAIN, "    if HAS_ACTION { scenario_action(); }",
     '    unsafe { core::arch::asm!("mrs {t}, SCTLR_EL1", "bic {t}, {t}, #(1<<19)", "msr SCTLR_EL1, {t}", "isb", t = out(reg) _); }\n'
     "    if HAS_ACTION { scenario_action(); }", "test-fault-wxn-exec", "protection missing"),
    ("rodata-mapped-writable", PAGETABLE, "Perm::Ro => (ATTR_NORMAL, AP_RO_EL1, SH_INNER, PXN | UXN),",
     "Perm::Ro => (ATTR_NORMAL, AP_RW_EL1, SH_INNER, PXN | UXN),", "test-fault-write-rodata", None),
    ("text-mapped-writable", PAGETABLE, "Perm::Rx => (ATTR_NORMAL, AP_RO_EL1, SH_INNER, UXN),",
     "Perm::Rx => (ATTR_NORMAL, AP_RW_EL1, SH_INNER, UXN),", "test-fault-write-text", None),
    ("data-without-pxn", PAGETABLE, "Perm::Rw => (ATTR_NORMAL, AP_RW_EL1, SH_INNER, PXN | UXN),",
     "Perm::Rw => (ATTR_NORMAL, AP_RW_EL1, SH_INNER, UXN),", "test-fault-exec-data", None),
    ("access-flag-missing", PAGETABLE, "(sh << SH_SHIFT) | AF | xn", "(sh << SH_SHIFT) | xn", "normal", None),
    ("uart-as-normal-memory", PAGETABLE, "Perm::Device => (ATTR_DEVICE, AP_RW_EL1, SH_NONE, PXN | UXN),",
     "Perm::Device => (ATTR_NORMAL, AP_RW_EL1, SH_NONE, PXN | UXN),", "normal", None),
    ("null-page-mapped", PAGETABLE, "    put(&mut tables[L2_RAM][0], table_descriptor(table_at(L3_IMG)));",
     "    put(&mut tables[L2_DEV][0], block_descriptor(0, Perm::Rw));\n"
     "    put(&mut tables[L2_RAM][0], table_descriptor(table_at(L3_IMG)));", "test-fault-null", None),
    ("dtb-zone-mapped", PAGETABLE,
     "if (RESERVED_END..IMAGE_WINDOW_END).contains(&page) {\n            return self.regions().iter().find(|r| r.start <= page && page < r.end).map_or(Perm::Unmapped, |r| r.perm);",
     "if (RAM_BASE..IMAGE_WINDOW_END).contains(&page) {\n            return self.regions().iter().find(|r| r.start <= page && page < r.end).map_or(Perm::Rw, |r| r.perm);",
     "normal", None),
    # Second layer: the in-guest verification is bypassed, so only the real hardware fault can catch the mutant.
    ("rodata-writable-and-verify-bypassed", PAGETABLE, "Perm::Ro => (ATTR_NORMAL, AP_RO_EL1, SH_INNER, PXN | UXN),",
     "Perm::Ro => (ATTR_NORMAL, AP_RW_EL1, SH_INNER, PXN | UXN),", "test-fault-write-rodata", "protection missing",
     (("kernel/src/arch/aarch64/mmu.rs",
      "    pagetable::verify(|pa| unsafe { read_volatile((KERNEL_BASE + pa) as *const u64) }, base, &layout, physical(addr_of!(empty_ttbr0)))?;",
      "    let _ = pagetable::verify(|pa| unsafe { read_volatile((KERNEL_BASE + pa) as *const u64) }, base, &layout, physical(addr_of!(empty_ttbr0)));"),)),
    # --- lot 3: stacks, guards, interrupts ---
    ("kernel-stack-guard-mapped", MMU, "&[physical(addr_of!(__stack_guard)), physical(addr_of!(__exc_guard))]",
     "&[physical(addr_of!(__exc_guard))]", "test-stack-overflow", None),
    ("exception-stack-guard-mapped", MMU, "&[physical(addr_of!(__stack_guard)), physical(addr_of!(__exc_guard))]",
     "&[physical(addr_of!(__stack_guard))]", "test-exception-stack-overflow", None),
    ("irq-unmasked-inside-handler", IRQ, "    let entry = timer::counter();\n    ENTRIES.fetch_add",
     "    let entry = timer::counter();\n    arch::irq_unmask();\n    ENTRIES.fetch_add", "normal", None),
    ("eoi-omitted", IRQ, "    gic::end_of_interrupt(raw);\n    Ok(())", "    Ok(())", "normal", None),
    ("irq-vector-fatal", VECTORS, "VECTOR irq_sp0_entry         // 1  IRQ", "VECTOR fatal_stub_3          // 1  IRQ", "normal", None),
    ("exception-stack-is-kernel-stack", BOOT, "    ldr x0, =__exc_top\n    mov sp, x0", "    ldr x0, =__stack_top\n    mov sp, x0",
     "test-stack-overflow", None),
    ("emergency-stack-not-used", VECTORS, "    ldr x9, =__emerg_top\n    mov sp, x9\n", "    nop\n    nop\n",
     "test-exception-stack-overflow", None),
    ("frame-restore-skips-x2-x3", VECTORS, "    ldp x2, x3, [sp, #16]\n    ldp x4, x5, [sp, #32]\n    ldp x6, x7, [sp, #48]\n    ldp x8, x9, [sp, #64]\n    ldp x10, x11, [sp, #80]\n    ldp x12, x13, [sp, #96]\n    ldp x14, x15, [sp, #112]\n    ldp x16, x17, [sp, #128]\n    ldp x18, x19, [sp, #144]\n    ldp x20, x21, [sp, #160]",
     "    ldp x4, x5, [sp, #32]\n    ldp x6, x7, [sp, #48]\n    ldp x8, x9, [sp, #64]\n    ldp x10, x11, [sp, #80]\n    ldp x12, x13, [sp, #96]\n    ldp x14, x15, [sp, #112]\n    ldp x16, x17, [sp, #128]\n    ldp x18, x19, [sp, #144]\n    ldp x20, x21, [sp, #160]",
     "normal", "not preserved"),
    ("frame-save-skips-x30", VECTORS, "    str x30, [sp, #240]\n", "    nop\n", "normal", None),
    # --- lot 4: DTB mapping, allocator, parser ---
    ("dtb-zone-fully-mapped", PAGETABLE, "if (RAM_BASE..self.dtb_end).contains(&page) {\n            return Perm::Ro;",
     "if (RAM_BASE..RESERVED_END).contains(&page) {\n            return Perm::Ro;", "test-fault-past-dtb", None),
    ("dtb-zone-fully-mapped-and-verify-bypassed", PAGETABLE, "if (RAM_BASE..self.dtb_end).contains(&page) {\n            return Perm::Ro;",
     "if (RAM_BASE..RESERVED_END).contains(&page) {\n            return Perm::Ro;", "test-fault-past-dtb", "protection missing",
     (("kernel/src/arch/aarch64/mmu.rs",
       "    pagetable::verify(|pa| unsafe { read_volatile((KERNEL_BASE + pa) as *const u64) }, base, &layout, physical(addr_of!(empty_ttbr0)))?;",
       "    let _ = pagetable::verify(|pa| unsafe { read_volatile((KERNEL_BASE + pa) as *const u64) }, base, &layout, physical(addr_of!(empty_ttbr0)));"),)),
    ("dtb-writable", PAGETABLE, "if (RAM_BASE..self.dtb_end).contains(&page) {\n            return Perm::Ro;",
     "if (RAM_BASE..self.dtb_end).contains(&page) {\n            return Perm::Rw;", "test-fault-write-dtb", "protection missing"),
    ("pmm-free-keeps-frame-used", PMM, "        set(self.used, index, false);\n        self.free += 1;", "        self.free += 1;", "normal", None),
    ("pmm-poison-never-verified", PMM, "if get(self.poisoned, index) && !mem.verify(self.base + index * FRAME, POISON) {",
     "if false && get(self.poisoned, index) && !mem.verify(self.base + index * FRAME, POISON) {", "normal", None),
    ("pmm-reserved-frames-freeable", PMM, "        if get(self.reserved, index) {\n            return Err(PmmError::Reserved);\n        }\n        if self.check_double_free",
     "        if self.check_double_free", "normal", None),
    ("pmm-contiguous-not-atomic", PMM, "                if !self.verify_or_quarantine(index, mem) {\n                    continue 'search;\n                }",
     "                if !self.verify_or_quarantine(index, mem) {\n                    continue 'search;\n                }\n                self.take(index);", "normal", None),
    ("fdt-base-and-size-swapped", FDT, "let (base, size) = (cells(start, address_cells)?, cells(start + address_cells * 4, size_cells)?);",
     "let (size, base) = (cells(start, address_cells)?, cells(start + address_cells * 4, size_cells)?);", "normal", None),
    # --- lot 5.1: higher half ---
    ("ttbr0-never-retired", MMU, "let retire = !cfg!(feature = \"missing-ttbr0-disable\");", "let retire = false;", "normal", None),
    ("wxn-not-set-after-switch", MMU, 'asm!("mrs {t}, SCTLR_EL1", "orr {t}, {t}, {wxn}", "msr SCTLR_EL1, {t}", "isb",',
     'asm!("mrs {t}, SCTLR_EL1", "orr {t}, {t}, {wxn}", "isb",', "normal", None),
    ("final-tables-never-installed", MMU, "    unsafe { TTBR1_SWITCH(root) };", "    let _ = root;", "normal", None),
    ("descriptors-hold-virtual-addresses", MMU, "    let base = base_va - KERNEL_BASE;", "    let base = base_va;", "normal", None),
    ("direct-map-offset-wrong", "kernel/src/platform/qemu_virt/mod.rs", "    KERNEL_BASE + pa\n", "    KERNEL_BASE + pa + 0x1000\n", "normal", None),
    ("vectors-left-low", BOOT, "    ldr x0, =__vectors\n    msr vbar_el1, x0", "    ldr x0, =__vectors\n    sub x0, x0, x19\n    msr vbar_el1, x0", "normal", None),
    ("boot-tables-skip-uxn", BOOT, "    orr x2, x2, x4                     // UXN: never executable from EL0\n", "", "normal", None),
    # --- lot 5.2: kernel heap ---
    ("heap-poison-never-checked", HEAP, "if self.poison && !intact(object, class) {", "if false && self.poison && !intact(object, class) {", "normal", None),
    ("heap-free-keeps-allocated-bit", HEAP, "            set(&mut (*slab).bitmap, slot, false);\n", "", "normal", None),
    ("heap-large-pages-never-returned", HEAP, "        if !self.pages.free(base, data_pages + 1) {\n            return Err(HeapError::Invalid);\n        }\n        self.large_pages -= data_pages + 1;", "        self.large_pages -= data_pages + 1;", "normal", None),
    ("heap-empty-slab-kept", HEAP, "            if (*slab).used == 0 {", "            if false && (*slab).used == 0 {", "normal", None),
    ("heap-alignment-ignored", HEAP, "        let need = size.max(align).max(16);\n        let block = if need <= MAX_SMALL {", "        let need = size.max(16);\n        let block = if need <= MAX_SMALL {", "normal", None),
    ("heap-quarantine-bit-ignored", HEAP, "if bit(&(*slab).quar, slot) || (self.check_double_free && !allocated) {", "if self.check_double_free && !allocated {", "normal", None),
    ("heap-large-header-unchecked", HEAP, "if (*header).magic != LARGE_MAGIC || (*header).data_pages as usize != data_pages {", "if false {", "normal", None),
    ("heap-ownership-not-checked", HEAP, "        if !self.pages.owns(page) {\n            return Err(HeapError::Invalid);\n        }\n        let slab", "        let slab", "normal", None),
    ("heap-reentrancy-guard-off", KALLOC, "if self.busy.swap(true, SeqCst) {", "if false && self.busy.swap(true, SeqCst) {", "normal", None),
    ("heap-class-off-by-one", HEAP, "CLASSES.iter().position(|&class| class >= need)", "CLASSES.iter().position(|&class| class > need)", "normal", None),
    # --- lot 7.1: user address spaces ---
    ("user-pages-global", PAGETABLE, "| AF | xn | if user { NG } else { 0 }", "| AF | xn", "normal", None),
    ("user-ro-writable", PAGETABLE, "Perm::UserRo => (ATTR_NORMAL, AP_RO_ALL, SH_INNER, PXN | UXN),", "Perm::UserRo => (ATTR_NORMAL, AP_RW_ALL, SH_INNER, PXN | UXN),", "normal", None),
    ("user-rx-kernel-executable", PAGETABLE, "Perm::UserRx => (ATTR_NORMAL, AP_RO_ALL, SH_INNER, PXN),", "Perm::UserRx => (ATTR_NORMAL, AP_RO_ALL, SH_INNER, 0),", "normal", None),
    ("user-rw-executable", PAGETABLE, "Perm::UserRw => (ATTR_NORMAL, AP_RW_ALL, SH_INNER, PXN | UXN),", "Perm::UserRw => (ATTR_NORMAL, AP_RW_ALL, SH_INNER, PXN),", "normal", None),
    ("aspace-frames-not-zeroed", ASPACE, "    memory::with_allocator(|frames| frames.alloc_zeroed(&mut DirectMap))?.ok()", "    memory::with_allocator(|frames| frames.alloc(&mut DirectMap))?.ok()", "normal", None),
    ("aspace-leaf-not-freed", ASPACE, "                                    free_frame(entry & ADDRESS_MASK);", "                                    let _ = entry;", "normal", None),
    ("aspace-tables-not-freed", ASPACE, "                            free_frame(l3);", "                            let _ = l3;", "normal", None),
    ("aspace-deactivate-noop", ASPACE, "        unsafe { asm!(\"msr TTBR0_EL1, {v}\", \"isb\", v = in(reg) empty, options(nostack)) };", "        let _ = empty;", "normal", None),
    ("aspace-asid-not-in-ttbr", ASPACE, "self.root | (u64::from(asid.value) << 48)", "self.root", "normal", None),
    ("aspace-refuses-nothing-in-range", ASPACE, "        if va % PAGE_SIZE != 0 || va < USER_MIN || va >= USER_MAX {", "        if va % PAGE_SIZE != 0 {", "normal", None),
    ("aspace-kernel-perm-accepted", ASPACE, "    matches!(perm, Perm::UserRo | Perm::UserRx | Perm::UserRw)", "    true", "normal", None),
    # --- lot 7.2a: EL0 entry/exit, processes ---
    ("el0-pan-not-parked", PROCESS, "fn enter_kernel(frame: &Frame, kind: usize) {\n    AddressSpace::deactivate();", "fn enter_kernel(frame: &Frame, kind: usize) {", "normal", None),
    ("el0-ttbr0-not-installed-after-kernel-svc", MAIN, "        process::before_eret(unsafe { &mut *frame });\n        return;", "        return;", "normal", None),
    ("el0-syscall-result-after-swap", PROCESS, "            frame.x[0] = 0; // the result goes into the *caller's* frame, before the scheduler may swap it out\n            sched::on_svc(frame, SVC_YIELD);", "            sched::on_svc(frame, SVC_YIELD);\n            frame.x[0] = 0;", "normal", None),
    ("el0-initial-spsr-zero", PROCESS, "pub const INITIAL_SPSR: u64 = 0x340;", "pub const INITIAL_SPSR: u64 = 0;", "normal", None),
    ("el0-tpidr-not-saved", PROCESS, "            process.tpidr = tpidr;", "            let _ = tpidr;", "normal", None),
    ("el0-uct-left-enabled", PROCESS, "const SCTLR_CLEAR: u64 = (1 << 26) | (1 << 24) | (1 << 18) | (1 << 16) | (1 << 15) | (1 << 14) | (1 << 9);", "const SCTLR_CLEAR: u64 = (1 << 26) | (1 << 24) | (1 << 18) | (1 << 16) | (1 << 14) | (1 << 9);", "normal", None),
    ("el0-space-not-destroyed-on-exit", PROCESS, "        process.space.destroy();\n    }\n    frame.x[0] = code as u64;", "        let _ = process;\n    }\n    frame.x[0] = code as u64;", "normal", None),
    ("el0-syscall-number-truncated", PROCESS, "    match frame.x[8] {", "    match frame.x[8] as u32 as u64 {", "normal", None),
    ("el0-unknown-svc-immediate-served", PROCESS, "    if esr & 0xffff != 0 {\n        frame.x[0] = ENOSYS as u64;\n        return;\n    }\n", "", "normal", None),
    ("el0-tick-irq-no-before-eret", MAIN, "    process::before_eret(unsafe { &mut *frame });\n}", "}", "normal", None),
    # --- lot 6.1: VMM and guarded stacks ---
    ("vmm-frames-not-returned", VMM, "            memory::with_allocator(|frames| frames.free(frame, &mut DirectMap));", "            let _ = frame;", "normal", None),
    ("vmm-slot-never-freed", VMM, "    with(|vmm| vmm.slots.free(stack.slot));", "    let _ = stack.slot;", "normal", None),
    ("vmm-stack-not-zeroed", VMM, "    memory::with_allocator(|frames| frames.alloc_zeroed(&mut DirectMap))?.ok()", "    memory::with_allocator(|frames| frames.alloc(&DirectMap))?.ok()", "normal", None),
    ("vmm-stack-executable", VMM, "with(|vmm| vmm.map(low + index as u64 * PAGE_SIZE, frame, Perm::Rw)).ok()", "with(|vmm| vmm.map(low + index as u64 * PAGE_SIZE, frame, Perm::Rx)).ok()", "normal", None),
    ("slots-lowest-first-broken", SLOTS, "let bit = (!*word).trailing_zeros() as usize;", "let bit = 63 - (!*word).leading_zeros() as usize;", "normal", None),
    # --- lot 6.2: threads and context switch ---
    ("sched-outgoing-frame-not-saved", SCHED, "        frames[previous as usize] = *frame;\n", "", "normal", None),
    ("sched-incoming-frame-not-loaded", SCHED, "        *frame = frames[next as usize];\n", "", "normal", None),
    ("sched-initial-spsr-masks-irq", SCHED, "const INITIAL_SPSR: u64 = 0x344;", "const INITIAL_SPSR: u64 = 0x3c4;", "normal", None),
    ("sched-initial-spsr-uses-sp-el1", SCHED, "const INITIAL_SPSR: u64 = 0x344;", "const INITIAL_SPSR: u64 = 0x345;", "normal", None),
    ("sched-stack-not-released-on-join", SCHED, "                    if let Some(stack) = stacks[target as usize].take() {\n                        vmm::free_stack(&stack);\n                    }", "                    let _ = stacks[target as usize].take();", "normal", None),
    ("sched-join-never-blocks", SCHED, "            Join::Blocked(previous, next) => {\n                frame.x[0] = 1; // resume path: \"woken, ask again\"\n                swap(core, frames, previous, next, frame);\n            }", "            Join::Blocked(_, _) => frame.x[0] = 1,", "normal", None),
    ("sched-exit-code-lost", SCHED, "core.exit_current(BOOT_CORE, frame.x[0] as i64)", "core.exit_current(BOOT_CORE, 0)", "normal", None),
    ("sched-fifo-broken-lifo-ready", SCORE, "        if queue.tail == NONE {\n            queue.head = tid;\n        } else {", "        if queue.tail == NONE || true {\n            self.slots[tid as usize].next = queue.head;\n            queue.head = tid;\n            if queue.tail == NONE { queue.tail = tid; }\n            return;\n        } else {", "normal", None),
    # --- lot 6.3: preemption, sleeping, locking ---
    ("sched-tick-never-preempts", SCHED, "if reschedule && (PREEMPT.load(Relaxed) || Sched::is_idle(core.current(BOOT_CORE))) {", "if reschedule && Sched::is_idle(core.current(BOOT_CORE)) {", "normal", None),
    ("sched-sleep-deadline-too-early", SCHED, "let wake_at = now_ticks().saturating_add(frame.x[0]).saturating_add(1);", "let wake_at = now_ticks().saturating_add(frame.x[0]);", "normal", None),
    ("mutex-no-handoff", SCHED, "        self.owner.set(self.waiters.wake_one().unwrap_or(NONE));", "        let _ = self.waiters.wake_one();\n        self.owner.set(NONE);", "normal", None),
    ("mutex-lock-ignores-owner", SCHED, "        if self.owner.get() == NONE {\n            self.owner.set(me);\n        } else {", "        if true {\n            self.owner.set(me);\n        } else {", "normal", None),
    ("semaphore-post-double-counts", SCHED, "        if self.waiters.wake_one().is_none() {\n            self.count.set(self.count.get() + 1);\n        }", "        let _ = self.waiters.wake_one();\n        self.count.set(self.count.get() + 1);", "normal", None),
    ("sched-stop-leaves-timer-running", SCHED, "    arch::irq_mask();\n    timer::stop();\n    crate::irq::SCHEDULER_TICK.store(0, SeqCst);", "    arch::irq_mask();\n    crate::irq::SCHEDULER_TICK.store(0, SeqCst);", "normal", None),
    ("sched-tick-no-rearm", SCHED, "    NEXT_COMPARE.store(next, Relaxed);\n    timer::start_at(next);", "    NEXT_COMPARE.store(next, Relaxed);", "normal", None),
    # --- lot 6 review fixes ---
    ("sched-join-frees-slot-before-stack", SCORE, "            return Join::Done(self.slots[target as usize].exit_code);", "            let code = self.slots[target as usize].exit_code;\n            self.slots[target as usize] = EMPTY;\n            return Join::Done(code);", "normal", None),
    ("sched-second-joiner-allowed", SCORE, " || !self.slots[target as usize].joiners.is_empty() {", " {", "normal", None),
    ("fp-not-trapped", BOOT, "    msr cpacr_el1, xzr  ", "    mov x2, #(3 << 20)\n    msr cpacr_el1, x2  ", "normal", None),
    ("mutex-relock-allowed", SCHED, "        if self.owner.get() == me {\n            crate::fatal_panic(\"mutex_relock\"); // recursive locking would silently unbalance the next unlock\n        }\n", "", "test-mutex-relock", None),
    ("sched-reaper-does-nothing", SCHED, "        while let Some(tid) = core.take_detached_zombie() {", "        while let Some(tid) = core.take_detached_zombie().filter(|_| false) {", "normal", None),
    ("gic-page-mapped-as-memory", PAGETABLE, "page_descriptor(GICD_PAGE, Perm::Device)", "page_descriptor(GICD_PAGE, Perm::Rw)",
     "normal", None),
    ("stale-tcr-ips", PAGETABLE, "parange << 32)", "0 << 32)", "normal", None),
    # --- lot 7.2b: ELF loader, user-memory walker. "host:<module>" mutants are judged by that module's own unit tests. ---
    # (`checked_add` on the range end is redundant with the 2^39 bound on `va` and `MAX_COPY`: an equivalent mutant, not listed.)
    ("uc-no-2pow39-check", USERCOPY, "if va < USER_MIN || va >> VA_BITS != 0 {", "if va < USER_MIN {", "host:usercopy", None),
    ("uc-no-top-of-space-check", USERCOPY, "    if end > 1 << VA_BITS {\n        return Err(Fault::OutOfRange);\n    }\n", "", "host:usercopy", None),
    ("uc-write-to-readonly", USERCOPY, "Access::Write if entry & AP_RDONLY != 0 => return Err(Fault::Permission),", "Access::Write if false => return Err(Fault::Permission),", "host:usercopy", None),
    ("uc-kernel-page-accepted", USERCOPY, "        if entry & AP_EL0 == 0 {\n            return Err(Fault::Permission);\n        }\n", "", "host:usercopy", None),
    ("uc-exec-ignores-uxn", USERCOPY, "Access::Exec if entry & UXN != 0 => return Err(Fault::Permission),", "Access::Exec if false => return Err(Fault::Permission),", "host:usercopy", None),
    ("uc-access-flag-ignored", USERCOPY, "if entry & AF == 0 || (entry >> ATTR_INDEX.0)", "if (entry >> ATTR_INDEX.0)", "host:usercopy", None),
    ("uc-device-memory-accepted", USERCOPY, " || (entry >> ATTR_INDEX.0) & ATTR_INDEX.1 != ATTR_NORMAL {", " {", "host:usercopy", None),
    ("uc-table-attributes-ignored", USERCOPY, "if entry & (TABLE_AP | TABLE_UXN | TABLE_PXN) != 0 {", "if entry & TABLE_AP != 0 {", "host:usercopy", None),
    ("uc-leaf-outside-ram-accepted", USERCOPY, "        if !mem.is_ram_frame(next) {\n            return Err(Fault::NotRam);\n        }\n        return Ok(next);", "        return Ok(next);", "host:usercopy", None),
    ("uc-table-outside-ram-accepted", USERCOPY, "            if !mem.is_ram_frame(next) {\n                return Err(Fault::NotRam);\n            }\n            table = next;", "            table = next;", "host:usercopy", None),
    ("uc-root-unchecked", USERCOPY, "if root % PAGE != 0 || !mem.is_ram_frame(root) {", "if false {", "host:usercopy", None),
    ("uc-wx-accepted", USERCOPY, "if entry & AP_RDONLY == 0 && entry & UXN == 0 {", "if false {", "host:usercopy", None),
    ("uc-pxn-not-required", USERCOPY, "        if entry & PXN == 0 {\n            return Err(Fault::BadDescriptor);\n        }\n", "", "host:usercopy", None),
    ("uc-block-descriptor-accepted", USERCOPY, "        if entry & NOT_BLOCK == 0 {\n            return Err(Fault::BadDescriptor); // blocks are never used for user memory\n        }\n", "", "host:usercopy", None),
    ("uc-no-length-bound", USERCOPY, "    if len > MAX_COPY {\n        return Err(Fault::TooLong);\n    }\n", "    if len > 8 * MAX_COPY {\n        return Err(Fault::TooLong);\n    }\n", "host:usercopy", None),
    ("uc-page-zero-accepted", USERCOPY, "pub const USER_MIN: u64 = PAGE;", "pub const USER_MIN: u64 = 0;", "host:usercopy", None),
    ("elf-page-copy-off-by-one", ELF, "((from - page) as usize, self.file_offset + (from - data_start) as usize, (to - from) as usize)", "((from - page) as usize, self.file_offset + (from - data_start) as usize, (to - from) as usize + 1)", "host:elf", None),
    ("elf-stack-guard-not-enforced", ELF, "        if end > IMAGE_LIMIT {\n            return Err(OverlapsStack);\n        }\n", "", "host:elf", None),
    ("elf-image-pages-unbounded", ELF, "if total > MAX_IMAGE_BYTES {", "if false {", "host:elf", None),
    ("loader-rx-mapped-rw", LOADER, "SegmentPerm::Rx => Perm::UserRx,", "SegmentPerm::Rx => Perm::UserRw,", "normal", None),
    ("loader-ro-mapped-rw", LOADER, "SegmentPerm::Ro => Perm::UserRo,", "SegmentPerm::Ro => Perm::UserRw,", "normal", None),
    ("loader-no-cleanup-on-error", LOADER, "        Err(error) => {\n            space.destroy();\n            Err(error)\n        }", "        Err(error) => Err(error),", "normal", None),
    ("loader-file-bytes-not-copied", LOADER, "            if len > 0 {", "            if len > 0 && segment.perm != SegmentPerm::Rw {", "normal", None),
    ("loader-stack-left-unmapped", LOADER, "    for page in 0..STACK_SIZE / PAGE {", "    for page in 0..0 {", "normal", None),
    ("patch-call-always-armed", PROCESS, "SYS_TEST_PATCH_CODE if TEST_PATCH_ARMED.load(SeqCst) => test_patch_code(frame),", "SYS_TEST_PATCH_CODE => test_patch_code(frame),", "normal", None),
    ("uaccess-patch-writes-without-exec-check", UACCESS, "usercopy::Access::Exec).map(|page| {", "usercopy::Access::Read).map(|page| {", "normal", None),
    # --- lot 7.3a: ABI v1, capabilities, console ---
    ("abi-handle-truncated", "kernel/src/sysabi.rs", "u32::try_from(raw).ok()\n}\n\n/// Rights", "Some(raw as u32)\n}\n\n/// Rights", "host:sysabi", None),
    ("abi-rights-truncated", "kernel/src/sysabi.rs", "u32::try_from(raw).ok()\n}\n\n/// Longest", "Some(raw as u32)\n}\n\n/// Longest", "host:sysabi", None),
    ("abi-write-not-clamped", "kernel/src/sysabi.rs", "core::cmp::min(requested, WRITE_MAX as u64) as usize", "requested as usize", "host:sysabi", None),
    ("abi-filter-passes-escape", "kernel/src/sysabi.rs", "b'\\n' | b'\\t' | 0x20..=0x7e => byte,", "b'\\n' | b'\\t' | 0x1b | 0x20..=0x7e => byte,", "host:sysabi", None),
    ("abi-filter-passes-cr", "kernel/src/sysabi.rs", "b'\\n' | b'\\t' | 0x20..=0x7e => byte,", "b'\\n' | b'\\t' | b'\\r' | 0x20..=0x7e => byte,", "host:sysabi", None),
    ("abi-brk-limit-ignored", "kernel/src/sysabi.rs", "    if addr > heap.limit {\n        return Err(ENOMEM);\n    }\n", "", "host:sysabi", None),
    ("abi-brk-shrink-allowed", "kernel/src/sysabi.rs", "    if addr < heap.cur {\n        return Err(EINVAL);\n    }\n", "", "host:sysabi", None),
    ("abi-brk-remaps-mapped-pages", "kernel/src/sysabi.rs", "map_from: heap.mapped, map_to: core::cmp::max(heap.mapped, to) })", "map_from: heap.cur & !(PAGE - 1), map_to: core::cmp::max(heap.mapped, to) })", "host:sysabi", None),
    ("abi-no-line-prefix", "kernel/src/sysabi.rs", "        if self.at_line_start {\n            emit(b'[');", "        if false {\n            emit(b'[');", "host:sysabi", None),
    ("abi-open-line-continued-by-other-pid", "kernel/src/sysabi.rs", "if !self.at_line_start && pid != self.last_pid {", "if false {", "host:sysabi", None),
    ("caps-generation-wraps", "kernel/src/caps.rs", "        if self.generation == u16::MAX {\n            self.retired = true;", "        if false {\n            self.retired = true;", "host:caps", None),
    ("caps-rights-not-masked-by-type", "kernel/src/caps.rs", "Some((object, rights & valid_rights(object)))", "Some((object, rights & rights::ALL))", "host:caps", None),
    # (caps-dup-ignores-type-mask: `held` is always a subset of the type's valid rights, so the second test of `duplicate` is redundant: an equivalent mutant, not listed.)
    ("sys-write-no-right-needed", PROCESS, "process.caps.require(Handle(handle), rights::WRITE)", "process.caps.require(Handle(handle), 0)", "normal", None),
    ("sys-write-unfiltered", PROCESS, "                *byte = sysabi::filter(*byte);", "                let _ = byte;", "normal", None),
    ("sys-write-no-prefix", PROCESS, "unsafe { (*core::ptr::addr_of_mut!(LINES)).feed(pid, byte, |out| if quiet { sink_push(out) } else { uart::byte(out) }) };", "if quiet { sink_push(byte) } else { uart::byte(byte) };", "normal", None),
    ("sys-brk-break-not-updated", PROCESS, "        process.heap.cur = plan.new_cur;\n", "", "normal", None),
    ("sys-cap-denied-is-badf", PROCESS, "CapError::Denied | CapError::WouldGrant => sysabi::EPERM,", "CapError::Denied | CapError::WouldGrant => sysabi::EBADF,", "normal", None),
    ("sys-cap-close-not-closing", PROCESS, "process.caps.close(Handle(handle))", "process.caps.lookup(Handle(handle)).map(|_| ())", "normal", None),
    # --- lot 7.3b: process identities, spawn / wait / kill ---
    ("procs-serial-reused", "kernel/src/procs.rs", "self.next_serial = self.next_serial.wrapping_add(1).max(1);", "self.next_serial = self.next_serial;", "host:procs", None),
    ("procs-identity-ignores-serial", "kernel/src/procs.rs", "    fn entry(&self, id: ProcId) -> Option<&Entry> {\n        self.entries.get(id.slot as usize).filter(|e| e.used && e.serial == id.serial)", "    fn entry(&self, id: ProcId) -> Option<&Entry> {\n        self.entries.get(id.slot as usize).filter(|e| e.used)", "host:procs", None),
    ("procs-orphan-not-freed", "kernel/src/procs.rs", "        let free = entry.refs == 0;\n        if free {\n            self.entries[slot] = EMPTY;\n        }\n        waiter", "        let free = false;\n        if free {\n            self.entries[slot] = EMPTY;\n        }\n        waiter", "host:procs", None),
    ("procs-status-lost-when-process-exits-last-ref-held", "kernel/src/procs.rs", "let free = !entry.live && entry.refs == 0;", "let free = !entry.live;", "host:procs", None),
    ("procs-second-waiter-allowed", "kernel/src/procs.rs", "            Some(Some(slot)) if slot == waiter.slot => {}\n            _ => return false,", "            _ => {}", "host:procs", None),
    # (procs-kill-flag-survives-exit: `kill_pending` also requires `live`, and a reused slot starts from EMPTY: a stale flag is unobservable (equivalent mutant), not listed.)
    ("procs-unpark-clears-other-waiters", "kernel/src/procs.rs", "            if target.waiter == Some(waiter.slot) {", "            if true {", "host:procs", None),
    ("sys-wait-elr-not-rewound", PROCESS, "            frame.elr -= 4; // run the `svc` again when woken", "            // run the `svc` again when woken", "normal", None),
    ("sys-kill-does-not-wake-parked", PROCESS, "                WAITERS[parked_on as usize].wake_all();\n            }", "                let _ = parked_on;\n            }", "normal", None),
    ("sys-kill-flag-not-consulted", PROCESS, ".is_some_and(|id| with_ptable(|table| table.kill_pending(id)));", ".is_some_and(|_| false);", "normal", None),
    ("sys-spawn-budget-not-spent", PROCESS, "        process.budget = remaining;\n", "        let _ = remaining;\n", "normal", None),
    ("sys-spawn-child-keeps-full-budget", PROCESS, "loaded.heap, &passed[..passed_count], remaining / 2);", "loaded.heap, &passed[..passed_count], remaining);", "normal", None),
    ("sys-spawn-source-needs-no-dup", PROCESS, "if held & rights::DUP == 0 || asked & !held != 0 ||", "if asked & !held != 0 ||", "normal", None),
    ("sys-spawn-rights-may-grow", PROCESS, "if held & rights::DUP == 0 || asked & !held != 0 || asked & !crate::caps::valid_rights(object) != 0 {", "if held & rights::DUP == 0 {", "normal", None),
    ("sys-spawn-child-not-detached", PROCESS, "    sched::detach(tid); // nobody joins a child", "    let _ = tid; // nobody joins a child", "normal", None),
    ("sys-terminate-keeps-references", PROCESS, "        process.caps.drain(|object, held| release(object, held));", "        process.caps.drain(|object, held| { let _ = (object, held); });", "normal", None),
    ("sys-cap-dup-no-reference", PROCESS, "            retain(object, held); // one more reference to the same object", "            let _ = (object, held); // one more reference to the same object", "normal", None),
    ("sys-spawn-parent-slot-unchecked", PROCESS, "        if !process.caps.has_free() {\n            return Err(sysabi::EMFILE);\n        }\n", "", "normal", None),
    # --- lot 8: pipes ---
    ("pipes-wrong-wrap", "kernel/src/pipes.rs", "pipe.data[(pipe.head + pipe.len + offset) % CAPACITY] = byte;", "pipe.data[(pipe.head + pipe.len + offset) % (CAPACITY - 1)] = byte;", "host:pipes", None),
    ("pipes-eof-before-drain", "kernel/src/pipes.rs", "return Some((if pipe.writers == 0 { Read::Eof } else { Read::Empty }, Wake::default()));", "return Some((Read::Empty, Wake::default()));", "host:pipes", None),
    ("pipes-eof-ignores-buffered-data", "kernel/src/pipes.rs", "        if pipe.len == 0 {\n            return Some((if pipe.writers", "        if pipe.len == 0 || pipe.writers == 0 {\n            return Some((if pipe.writers", "host:pipes", None),
    ("pipes-write-without-reader-succeeds", "kernel/src/pipes.rs", "        if pipe.readers == 0 {\n            return Some((Write::Broken, Wake::default()));\n        }\n", "", "host:pipes", None),
    ("pipes-last-writer-does-not-wake-readers", "kernel/src/pipes.rs", "let wake = Wake { readers: writer && pipe.writers == 0, writers: reader && pipe.readers == 0 };", "let wake = Wake { readers: false, writers: reader && pipe.readers == 0 };", "host:pipes", None),
    ("pipes-last-reader-does-not-wake-writers", "kernel/src/pipes.rs", "let wake = Wake { readers: writer && pipe.writers == 0, writers: reader && pipe.readers == 0 };", "let wake = Wake { readers: writer && pipe.writers == 0, writers: false };", "host:pipes", None),
    ("pipes-freed-with-one-end-left", "kernel/src/pipes.rs", "if pipe.readers == 0 && pipe.writers == 0 {\n            pipe.used = false;", "if pipe.readers == 0 || pipe.writers == 0 {\n            pipe.used = false;", "host:pipes", None),
    ("pipes-serial-reused", "kernel/src/pipes.rs", "self.next_serial = self.next_serial.wrapping_add(1).max(1);", "self.next_serial = self.next_serial;", "host:pipes", None),
    ("pipes-stale-id-accepted", "kernel/src/pipes.rs", "self.pipes.get_mut(id.slot as usize).filter(|p| p.used && p.serial == id.serial)", "self.pipes.get_mut(id.slot as usize).filter(|p| p.used)", "host:pipes", None),
    ("pipes-full-not-detected", "kernel/src/pipes.rs", "        if room == 0 {\n            return Some((Write::Full, Wake::default()));\n        }\n", "", "host:pipes", None),
    ("pipes-read-does-not-wake-writers", "kernel/src/pipes.rs", "Some((Read::Got(count), Wake { readers: false, writers: true }))", "Some((Read::Got(count), Wake::default()))", "host:pipes", None),
    ("sys-pipe-read-needs-no-right", PROCESS, "process.caps.require(Handle(handle), rights::READ)", "process.caps.require(Handle(handle), 0)", "normal", None),
    ("sys-pipe-read-consumes-before-checking-pointer", PROCESS, "        if wanted > 0 && !crate::uaccess::writable(&process.space, ptr, wanted) {\n            return Outcome::Fail(err(sysabi::EFAULT));\n        }\n", "", "normal", None),
    ("sys-pipe-read-no-restart", PROCESS, "    frame.elr -= 4;\n    PARKS.fetch_add(1, Relaxed);\n    if !IO_WAIT", "    PARKS.fetch_add(1, Relaxed);\n    if !IO_WAIT", "normal", None),
    ("sys-pipe-kill-does-not-wake-parked", PROCESS, "                wake_io(list);", "                let _ = list;", "normal", None),
    ("sys-pipe-close-keeps-reference", PROCESS, "            release(object, rights_held); // the last reference frees", "            let _ = (object, rights_held); // the last reference frees", "normal", None),
    ("sys-pipe-release-ignores-rights", PROCESS, "with_pipes(|table| table.release(PipeId { slot, serial }, held & rights::READ != 0, held & rights::WRITE != 0))", "with_pipes(|table| table.release(PipeId { slot, serial }, true, true))", "normal", None),
    ("sys-pipe-retain-ignores-rights", PROCESS, "with_pipes(|table| table.retain(PipeId { slot, serial }, held & rights::READ != 0, held & rights::WRITE != 0));", "with_pipes(|table| table.retain(PipeId { slot, serial }, true, true));", "normal", None),
    ("sys-pipe-created-with-too-few-slots-checked", PROCESS, "        if process.caps.free_slots() < 2 {\n            return Err(sysabi::EMFILE);\n        }\n", "", "normal", None),
    # --- lot 9: file system ---
    ("tmpfs-dotdot-allowed", "kernel/src/tmpfs.rs", " || parts.clone().any(|part| part == b\"..\")", "", "host:tmpfs", None),
    ("tmpfs-depth-unbounded", "kernel/src/tmpfs.rs", "if parts.clone().count() > MAX_DEPTH", "if false", "host:tmpfs", None),
    ("tmpfs-freed-while-open", "kernel/src/tmpfs.rs", "if node.used && node.links == 0 && node.opens == 0 {", "if node.used && node.links == 0 {", "host:tmpfs", None),
    ("tmpfs-stale-identity-accepted", "kernel/src/tmpfs.rs", "self.nodes.get(id.slot as usize).filter(|n| n.used && n.serial == id.serial).ok_or(FsError::Stale)\n    }\n\n    fn node_mut", "self.nodes.get(id.slot as usize).filter(|n| n.used).ok_or(FsError::Stale)\n    }\n\n    fn node_mut", "host:tmpfs", None),
    ("tmpfs-serial-reused", "kernel/src/tmpfs.rs", "self.next_serial = self.next_serial.wrapping_add(1).max(1);\n        let node = &mut self.nodes[slot];", "let node = &mut self.nodes[slot];", "host:tmpfs", None),
    ("tmpfs-total-not-enforced", "kernel/src/tmpfs.rs", "        if self.bytes + growth > MAX_TOTAL {\n            return Err(FsError::NoSpace);\n        }\n        let node = &mut self.nodes[id.slot as usize];", "        let node = &mut self.nodes[id.slot as usize];", "host:tmpfs", None),
    ("tmpfs-file-size-not-enforced", "kernel/src/tmpfs.rs", "        if end > MAX_FILE {\n            return Err(FsError::NoSpace);\n        }\n        let growth", "        let growth", "host:tmpfs", None),
    ("tmpfs-bytes-not-returned-on-free", "kernel/src/tmpfs.rs", "            self.bytes -= node.data.len();\n", "", "host:tmpfs", None),
    ("tmpfs-truncate-leaks-accounting", "kernel/src/tmpfs.rs", "        self.bytes = self.bytes - old + size;", "        self.bytes = self.bytes + size;", "host:tmpfs", None),
    ("tmpfs-unlink-nonempty-dir-allowed", "kernel/src/tmpfs.rs", "        if self.node(child)?.kind == Kind::Dir && !self.node(child)?.entries.is_empty() {\n            return Err(FsError::NotEmpty);\n        }\n", "", "host:tmpfs", None),
    ("tmpfs-create-over-existing", "kernel/src/tmpfs.rs", "        if parent.entries.iter().any(|e| &e.name[..e.len as usize] == name) {\n            return Err(FsError::Exists);\n        }\n", "", "host:tmpfs", None),
    ("tmpfs-entry-limit-removed", "kernel/src/tmpfs.rs", "        if parent.entries.len() >= MAX_ENTRIES {\n            return Err(FsError::NoSpace);\n        }\n", "", "host:tmpfs", None),
    ("tmpfs-slash-in-name-allowed", "kernel/src/tmpfs.rs", "!name.iter().any(|&b| b == b'/' || b == 0)", "!name.iter().any(|&b| b == 0)", "host:tmpfs", None),
    ("tmpfs-write-offset-overflow", "kernel/src/tmpfs.rs", "let end = offset.checked_add(data.len()).ok_or(FsError::NoSpace)?;", "let end = offset.wrapping_add(data.len());", "host:tmpfs", None),
    ("tmpfs-hole-not-zeroed", "kernel/src/tmpfs.rs", "            node.data.resize(end, 0);", "            node.data.resize(end, 0xAA);", "host:tmpfs", None),
    ("vfs-dir-rights-not-checked", "kernel/src/vfs.rs", "        if held & need_on_dir != need_on_dir {", "        if false {", "normal", None),
    ("vfs-open-count-not-retained", "kernel/src/vfs.rs", "    with_fs(|fs| {\n        let _ = fs.open(id);\n    });", "    let _ = id;", "normal", None),
    ("vfs-close-not-releasing", "kernel/src/vfs.rs", "    with_fs(|fs| fs.close(id));", "    let _ = id;", "normal", None),
    ("vfs-spawn-file-exec-right-not-needed", PROCESS, "process.caps.require(Handle(file), rights::READ | rights::EXEC)", "process.caps.require(Handle(file), rights::READ)", "normal", None),
    ("vfs-pwrite-needs-no-write-right", "kernel/src/vfs.rs", "let (node, _) = node_of(process, raw, rights::WRITE)?;\n        let wanted = (len as usize).min(IO_MAX);\n        let mut buffer", "let (node, _) = node_of(process, raw, 0)?;\n        let wanted = (len as usize).min(IO_MAX);\n        let mut buffer", "normal", None),
    ("vfs-trunc-without-write-right", "kernel/src/vfs.rs", "        if flags & O_TRUNC != 0 && wanted & rights::WRITE == 0 {\n            return Err(sysabi::EINVAL);\n        }\n", "", "normal", None),
    ("vfs-mkdir-needs-no-write", "kernel/src/vfs.rs", "node_of(process, raw, rights::READ | rights::WRITE)?;\n        let mut path", "node_of(process, raw, rights::READ)?;\n        let mut path", "normal", None),
    ("vfs-new-handle-gets-dup-always", "kernel/src/vfs.rs", "let granted = wanted | (held & rights::DUP);", "let granted = wanted | rights::DUP;", "normal", None),
    # --- lot 10: virtio-blk ---
    ("virtq-next-flag-missing", "kernel/src/virtq.rs", "(if last { 0 } else { DESC_NEXT })", "0", "host:virtq", None),
    ("virtq-write-flag-inverted", "kernel/src/virtq.rs", "(if buffer.device_writes { DESC_WRITE } else { 0 })", "(if buffer.device_writes { 0 } else { DESC_WRITE })", "host:virtq", None),
    ("virtq-descriptors-leak-on-completion", "kernel/src/virtq.rs", "        self.free += length;", "        self.free += 1;", "host:virtq", None),
    ("virtq-free-head-not-restored", "kernel/src/virtq.rs", "        self.free_head = head;\n        self.free += length;", "        self.free += length;", "host:virtq", None),
    ("virtq-forged-completion-accepted", "kernel/src/virtq.rs", "        if head >= self.layout.size || self.chain_len[usize::from(head)] == 0 {\n            return None; // a device that completes something never submitted: ignore (the caller sees no completion)\n        }\n", "", "host:virtq", None),
    ("virtq-full-not-detected", "kernel/src/virtq.rs", "        if (buffers.len() as u16) > self.free {\n            return Err(QueueError::Full);\n        }\n", "", "host:virtq", None),
    ("virtq-index-not-wrapping", "kernel/src/virtq.rs", "        self.avail_idx = self.avail_idx.wrapping_add(1);", "        self.avail_idx += 1;", "host:virtq", None),
    ("virtq-used-ring-unaligned", "kernel/src/virtq.rs", "let used = (avail_end + 3) & !3; // the used ring is 4-byte aligned", "let used = avail_end;", "host:virtq", None),
    ("virtq-ring-slot-not-masked", "kernel/src/virtq.rs", "let slot = self.avail_idx % self.layout.size;", "let slot = self.avail_idx;", "host:virtq", None),
    ("blk-range-unchecked", "kernel/src/blk.rs", "sector.checked_add(count).is_none_or(|end| end > self.sectors)", "false", "normal", None),
    ("blk-length-unchecked", "kernel/src/blk.rs", "if length == 0 || length % SECTOR != 0 || length > MAX_SECTORS * SECTOR || ", "if ", "normal", None),
    ("blk-status-ignored", "kernel/src/blk.rs", "        if code != 0 {\n            return Err(BlkError::Device(code));\n        }", "", "normal", None),
    ("blk-read-not-copied-back", "kernel/src/blk.rs", "core::ptr::copy_nonoverlapping(phys_to_virt(self.bounce) as *const u8, buffer.as_mut_ptr(), buffer.len())", "let _ = &buffer", "normal", None),
    ("blk-write-not-copied-in", "kernel/src/blk.rs", "core::ptr::copy_nonoverlapping(bytes.as_ptr(), phys_to_virt(self.bounce) as *mut u8, bytes.len())", "let _ = bytes", "normal", None),
    ("blk-notify-missing", "kernel/src/blk.rs", "        virtio::reg_write(self.mmio, mmio::QUEUE_NOTIFY, 0);\n", "", "normal", None),
    # (blk-version1-not-negotiated: QEMU's virtio-mmio v2 device offers VERSION_1 itself whatever the driver writes: unobservable under QEMU; not listed.)
    # (blk-flush-is-a-read: the effect of a flush (data on stable storage) cannot be observed without simulating a power failure: QEMU keeps its writes in the host page cache, which survives `kill -9`; not listed.)
    ("blk-write-is-a-read-request", "kernel/src/blk.rs", "        device.request(T_OUT, sector, None, Some(data))", "        device.request(T_IN, sector, None, Some(data))", "normal", None),
    # (blk-interrupt-never-acked: the driver polls and never enables the interrupt: an unacknowledged interrupt status is unobservable; not listed.)
    # --- lots 14: virtio-net, sockets ---
    ("net-frame-length-unchecked", "kernel/src/net.rs", "if frame.len() < 14 || frame.len() > MAX_FRAME {", "if frame.len() > MAX_FRAME * 4 {", "normal", None),
    # (net-header-not-zeroed: the transmit buffers come zeroed from the allocator and the header bytes are never written: equivalent; not listed.)
    ("net-rx-buffer-not-reposted", "kernel/src/net.rs", "            if self.rx.push(&mut Dma, &again).is_ok() {\n                virtio::reg_write(self.mmio, mmio::QUEUE_NOTIFY, RX);\n            }", "            let _ = again;", "normal", None),
    ("net-tx-buffer-never-reaped", "kernel/src/net.rs", "            self.tx_free[self.tx_free_count] = buffer;\n            self.tx_free_count += 1;\n        }\n    }\n\n    fn transmit", "            let _ = buffer;\n        }\n    }\n\n    fn transmit", "normal", None),
    # (net-oversized-frame-accepted: QEMU's user network never produces a frame longer than 1514 bytes: the guard cannot be exercised; not listed.)
    ("net-tx-notify-missing", "kernel/src/net.rs", "                virtio::reg_write(self.mmio, mmio::QUEUE_NOTIFY, TX);\n", "", "normal", None),
    ("net-mac-not-read", "kernel/src/net.rs", "        *byte = (virtio::reg_read(base, mmio::CONFIG + (i & !3)) >> (8 * (i & 3))) as u8;", "        *byte = 0;", "normal", None),
    ("sockets-listener-not-rearmed", "kernel/src/sockets.rs", "                let fresh = stack.add_tcp(BUFFER);\n                let armed = stack.sockets.get_mut::<tcp::Socket>(fresh).listen(port).is_ok();\n                if !armed {\n                    stack.sockets.remove(fresh);\n                }\n                return Some((index, handle, armed.then_some(fresh)));", "                return Some((index, handle, None));", "e2e", None),
    # (sockets-handshake-counted-as-ready: a connection still in SynReceived handed out by `accept` behaves like an established one, because `read` and `write` already wait in that state; under slirp the window is unobservable: equivalent; not listed.)
    ("sockets-port-reuse-allowed", "kernel/src/sockets.rs", "    if in_use {\n        return Err(sysabi::EADDRINUSE);\n    }\n", "", "normal", None),
    ("sockets-release-keeps-listener", "kernel/src/sockets.rs", "                stack.sockets.get_mut::<tcp::Socket>(handle).abort();\n                stack.sockets.remove(handle);\n            }\n        }\n    });\n    wake_all();", "                let _ = handle;\n            }\n        }\n    });\n    wake_all();", "normal", None),
    ("sockets-connect-refusal-reported-as-success", "kernel/src/sockets.rs", "            tcp::State::Closed => Io::Fail(sysabi::ECONNREFUSED),", "            tcp::State::Closed => Io::Done(0),", "normal", None),
    # (sockets-eof-reported-as-error: the difference (handler exit code 0 or 1) is invisible from outside the guest; not listed.)
    ("sockets-not-connected-write-accepted", "kernel/src/sockets.rs", "        Some(Kind::Fresh) => Err(sysabi::ENOTCONN),\n        Some(Kind::Listener { .. }) => Err(sysabi::ENOTCONN),", "        Some(Kind::Fresh) => Err(sysabi::EBADF),\n        Some(Kind::Listener { .. }) => Err(sysabi::EBADF),", "normal", None),
    ("sockets-net-right-not-checked", "kernel/src/sockets.rs", "match process.caps.require(Handle(handle), rights::NET) {", "match process.caps.require(Handle(handle), 0) {", "normal", None),
    # --- lot 13a: shell grammar (host)
    ("shparse-and-or-swapped", SHPARSE, "b'&' if next == Some(b'&') => return Ok((Token::And, at + 2)),", "b'&' if next == Some(b'&') => return Ok((Token::Or, at + 2)),", "host:user:shparse", None),
    ("shparse-append-as-truncate", SHPARSE, "b'>' if next == Some(b'>') => return Ok((Token::Append, at + 2)),", "b'>' if next == Some(b'>') => return Ok((Token::Out, at + 2)),", "host:user:shparse", None),
    ("shparse-pipe-as-or", SHPARSE, "b'|' => return Ok((Token::Pipe, at + 1)),", "b'|' => return Ok((Token::Or, at + 1)),", "host:user:shparse", None),
    ("shparse-background-accepted", SHPARSE, "b'&' => return Err(ParseError::Syntax),", "b'&' => return Ok((Token::Semi, at + 1)),", "host:user:shparse", None),
    ("shparse-trailing-and-accepted", SHPARSE, "        if pipeline.next == Connector::Seq {\n            pipeline.next = Connector::End;\n        } else {\n            return Err(ParseError::Syntax);\n        }", "        pipeline.next = Connector::End;", "host:user:shparse", None),
    ("shparse-single-quote-expands", SHPARSE, "                out.push(&raw[at + 1..at + 1 + close])?;", "                let mut inner = at + 1;\n                while inner < at + 1 + close {\n                    if raw[inner] == b'$' { inner = dollar(raw, inner, vars, status, &mut out)?; } else { out.push(&[raw[inner]])?; inner += 1; }\n                }", "host:user:shparse", None),
    ("shparse-double-quote-no-expand", SHPARSE, "                        b'$' => at = dollar(raw, at, vars, status, &mut out)?,\n                        b => {", "                        b => {", "host:user:shparse", None),
    ("shparse-status-not-substituted", SHPARSE, "            push_status(out, status)?;", "            push_status(out, 0)?;", "host:user:shparse", None),
    ("shparse-expand-truncates", SHPARSE, "        if self.len + bytes.len() > self.buffer.len() {\n            return Err(ExpandError::TooLong);", "        if self.len + bytes.len() > self.buffer.len() {\n            return Ok(());", "host:user:shparse", None),
    ("shparse-var-prefix-match", SHPARSE, "&self.names[i][..self.name_len[i] as usize] == name)", "name.starts_with(&self.names[i][..self.name_len[i] as usize]))", "host:user:shparse", None),
    ("shparse-set-always-new-slot", SHPARSE, "            Some(i) => i,\n            None => (0..VAR_COUNT)", "            Some(_) | None => (0..VAR_COUNT)", "host:user:shparse", None),
    ("shparse-args-overflow-silent", SHPARSE, "                    if stage.argc == MAX_ARGS {\n                        return Err(ParseError::TooMany);", "                    if stage.argc == MAX_ARGS {\n                        return Ok(None);", "host:user:shparse", None),
    ("shparse-stage-limit-off-by-one", SHPARSE, "if pipeline.count == MAX_STAGES {", "if pipeline.count + 1 == MAX_STAGES {", "host:user:shparse", None),
    ("shparse-validate-first-only", "user/src/shparse.rs", "    while let Some((pipeline, next)) = next_pipeline(line, at)? {", "    if let Some((pipeline, next)) = next_pipeline(line, at)? {", "host:user:shparse", None),
    ("shparse-redirect-target-may-be-operator", SHPARSE, "                if pending_redirect.is_some() {\n                    return Err(ParseError::Syntax);\n                }\n                if !started {", "                if !started {", "host:user:shparse", None),
    ("shparse-comment-inside-word-ends-line", SHPARSE, "            b if is_space(b) => break,\n            b'|'", "            b if is_space(b) || b == b'#' => break,\n            b'|'", "host:user:shparse", None),
    # --- lot 13b: open files with a cursor
    ("openfiles-release-frees-with-copies-left", "kernel/src/openfiles.rs", "        if entry.refs == 0 {\n            entry.used = false;", "        if entry.refs <= 1 {\n            entry.used = false;", "host:openfiles", None),
    ("openfiles-stale-id-accepted", "kernel/src/openfiles.rs", "filter(|e| e.used && e.serial == id.serial)", "filter(|e| e.used)", "host:openfiles", None),
    ("openfiles-serial-reused", "kernel/src/openfiles.rs", "self.next_serial = self.next_serial.wrapping_add(1).max(1);", "self.next_serial = self.next_serial;", "host:openfiles", None),
    ("openfiles-retain-ignored", "kernel/src/openfiles.rs", "            entry.refs += 1;", "            entry.refs += 0;", "host:openfiles", None),
    ("file-read-cursor-not-advanced", "kernel/src/vfs.rs", "files.set_cursor(id, view.cursor + count as u64)", "files.set_cursor(id, view.cursor)", "normal", None),
    ("file-append-ignored", "kernel/src/vfs.rs", "        let at = if view.append {", "        let at = if false && view.append {", "normal", None),
    ("file-write-cursor-not-advanced", "kernel/src/vfs.rs", "files.set_cursor(id, (at + count) as u64)", "files.set_cursor(id, at as u64)", "normal", None),
    ("file-stream-grants-all-rights", "kernel/src/vfs.rs", "let granted = (wanted & (rights::READ | rights::WRITE)) | (held & rights::DUP);", "let granted = rights::READ | rights::WRITE | (held & rights::DUP);", "normal", None),
    ("file-stream-on-directory-accepted", "kernel/src/vfs.rs", "            if stream && kind != Kind::File {", "            if false && stream && kind != Kind::File {", "normal", None),
    ("file-cap-dup-does-not-retain", "kernel/src/vfs.rs", "    with_files(|files| files.retain(id));", "    let _ = id;", "normal", None),
    ("file-last-release-keeps-node", "kernel/src/vfs.rs", "        release(NodeId { slot: node.slot, serial: node.serial });\n    }\n}\n\n/// `read` on a file", "        let _ = node;\n    }\n}\n\n/// `read` on a file", "normal", None),
    ("file-open-does-not-hold-node", "kernel/src/vfs.rs", "with_fs(|fs| fs.open(node)).map_err(fs_errno).and_then(|()| {", "Ok::<(), u64>(()).and_then(|()| {", "normal", None),
    ("file-append-without-stream-accepted", "kernel/src/vfs.rs", "if flags & O_APPEND != 0 && (!stream || wanted & rights::WRITE == 0) {", "if flags & O_APPEND != 0 && wanted & rights::WRITE == 0 {", "normal", None),
    ("file-stream-without-right-accepted", "kernel/src/vfs.rs", "|| wanted & (rights::READ | rights::WRITE) == 0) {\n            return Err(sysabi::EINVAL);", "|| false) {\n            return Err(sysabi::EINVAL);", "normal", None),
    # --- lot 13c: argv, line reader, counters, standard commands
    ("argv-nul-accepted", "user/src/argv.rs", "        if word.contains(&0) {", "        if false && word.contains(&0) {", "host:user:argv", None),
    ("argv-limit-off-by-one", "user/src/argv.rs", "if at + word.len() + 1 > limit {", "if at + word.len() + 1 >= limit {", "host:user:argv", None),
    ("argv-cut-block-accepted", "user/src/argv.rs", "block.last().is_some_and(|&b| b != 0)", "false", "host:user:argv", None),
    ("argv-empty-word-lost", "user/src/argv.rs", "        let end = self.rest.iter().position(|&b| b == 0)?;\n        let word = &self.rest[..end];\n        self.rest = &self.rest[end + 1..];\n        Some(word)", "        let end = self.rest.iter().position(|&b| b == 0)?;\n        let word = &self.rest[..end];\n        self.rest = &self.rest[end + 1..];\n        if word.is_empty() { return self.next(); }\n        Some(word)", "host:user:argv", None),
    ("lines-long-line-dropped", "user/src/lines.rs", "                return Err(LineError::TooLong);", "                self.end = 0;\n                continue;", "host:user:lines", None),
    ("lines-source-error-is-eof", "user/src/lines.rs", "                return Err(LineError::Source(got));", "                self.eof = true;\n                continue;", "host:user:lines", None),
    ("lines-last-line-dropped", "user/src/lines.rs", "                if self.start == self.end {\n                    return Ok(None);\n                }", "                return Ok(None);", "host:user:lines", None),
    ("lines-newline-kept", "user/src/lines.rs", "                let line = self.start..self.start + at;", "                let line = self.start..self.start + at + 1;", "host:user:lines", None),
    ("textutil-word-state-lost-between-chunks", "user/src/textutil.rs", "    pub fn feed(&mut self, chunk: &[u8]) {\n", "    pub fn feed(&mut self, chunk: &[u8]) {\n        self.in_word = false;\n", "host:user:textutil", None),
    ("textutil-bytes-not-counted", "user/src/textutil.rs", "        self.bytes += chunk.len() as u64;", "        self.bytes += 0;", "host:user:textutil", None),
    ("textutil-cr-not-space", "user/src/textutil.rs", "b' ' | b'\\t' | b'\\n' | b'\\r' | 0x0b | 0x0c", "b' ' | b'\\t' | b'\\n' | 0x0b | 0x0c", "host:user:textutil", None),
    ("textutil-vtab-not-space", "user/src/textutil.rs", "b' ' | b'\\t' | b'\\n' | b'\\r' | 0x0b | 0x0c", "b' ' | b'\\t' | b'\\n' | b'\\r' | 0x0c", "host:user:textutil", None),
    ("textutil-newline-not-counted", "user/src/textutil.rs", "            if byte == b'\\n' {\n                self.lines += 1;", "            if byte == b'\\r' {\n                self.lines += 1;", "host:user:textutil", None),
    ("textutil-match-prefix-only", "user/src/textutil.rs", "line.windows(pattern.len()).any(|window| window == pattern)", "line.starts_with(pattern)", "host:user:textutil", None),
    ("echo-dash-n-anywhere", "user/src/bin/echo.rs", "if options && word == b\"-n\" {", "if word == b\"-n\" {", "normal", None),
    ("echo-newline-with-dash-n", "user/src/bin/echo.rs", "    if newline && !write_all(stdio::STDOUT, b\"\\n\") {", "    if !write_all(stdio::STDOUT, b\"\\n\") {", "normal", None),
    ("cat-ignores-stdin", "user/src/bin/cat.rs", "    if !any && copy(stdio::STDIN).is_err() {", "    if false && !any && copy(stdio::STDIN).is_err() {", "normal", None),
    ("cat-open-error-status-lost", "user/src/bin/cat.rs", "            complain(name, error_text(file));\n            status = 1;", "            complain(name, error_text(file));", "normal", None),
    ("wc-no-total", "user/src/bin/wc.rs", "    if nfiles > 1 {\n        show(&total, want, b\"total\");", "    if false {\n        show(&total, want, b\"total\");", "normal", None),
    ("wc-default-shows-nothing", "user/src/bin/wc.rs", "    if want == [false; 3] {", "    if false {", "normal", None),
    ("wc-words-and-bytes-swapped", "user/src/bin/wc.rs", "b'l' => 0, b'w' => 1, _ => 2", "b'l' => 0, b'w' => 2, _ => 1", "normal", None),
    ("grep-inverted-selection", "user/src/bin/grep.rs", "if contains(line, pattern) != invert {", "if contains(line, pattern) == invert {", "normal", None),
    ("grep-status-always-zero", "user/src/bin/grep.rs", "if failed { 2 } else if total > 0 { 0 } else { 1 }", "if failed { 2 } else { 0 }", "normal", None),
    ("grep-no-file-prefix", "user/src/bin/grep.rs", "let prefix: &[u8] = if nfiles > 1 { name } else { b\"\" };", "let prefix: &[u8] = b\"\";", "normal", None),
    ("grep-error-hidden-by-match", "user/src/bin/grep.rs", "if failed { 2 } else if total > 0", "if total > 0 { 0 } else if failed { 2 } else if total > 0", "normal", None),
    ("status-overflow-clamped", "user/src/bin/status.rs", "if code > 255 { 2 }", "if code > 255 { 255 }", "normal", None),
    ("stdio-absolute-path-uses-cwd", "user/src/lib.rs", "Some(rest) if !rest.is_empty() => openat(stdio::ROOT, rest, flags),", "Some(rest) if !rest.is_empty() => openat(stdio::CWD, rest, flags),", "normal", None),
    ("stdio-relative-path-uses-root", "user/src/lib.rs", "None => openat(stdio::CWD, path, flags),", "None => openat(stdio::ROOT, path, flags),", "normal", None),
    # --- lots 13d-13f: shell executor (end to end)
    ("sh-and-or-swapped", "user/src/bin/sh.rs", "            Connector::And => session.status == 0,", "            Connector::And => session.status != 0,", "e2e:tests.test_server_shell", None),
    ("sh-or-always-runs", "user/src/bin/sh.rs", "            Connector::Or => session.status != 0,", "            Connector::Or => true,", "e2e:tests.test_server_shell", None),
    ("sh-pipeline-status-from-first-stage", "user/src/bin/sh.rs", "            last = normal_status(raw);", "            if k == 0 { last = normal_status(raw); }", "e2e:tests.test_server_shell", None),
    ("sh-builtin-status-not-recorded", "user/src/bin/sh.rs", "            let (status, keep) = builtin(session, &words[..count]);\n            session.status = status;", "            let (status, keep) = builtin(session, &words[..count]);\n            let _ = status;", "e2e:tests.test_server_shell", None),
    ("sh-pipe-write-end-kept", "user/src/bin/sh.rs", "        if k + 1 < stages.len() {\n            drop_cap(&mut pipes[k][1]);\n        }", "        if k + 1 < stages.len() {\n            let _ = &pipes;\n        }", "e2e:tests.test_server_shell", None),
    ("sh-only-last-stage-waited", "user/src/bin/sh.rs", "    for k in 0..started {\n        let mut raw = 0i64;", "    for k in started.saturating_sub(1)..started {\n        let mut raw = 0i64;", "e2e:tests.test_server_shell", None),
    ("sh-append-truncates", "user/src/bin/sh.rs", "RedirKind::Append => open::CREATE | open::WRITE | open::APPEND,", "RedirKind::Append => open::CREATE | open::TRUNC | open::WRITE,", "e2e:tests.test_server_shell", None),
    ("sh-output-redirection-keeps-old-tail", "user/src/bin/sh.rs", "RedirKind::Out => open::CREATE | open::TRUNC | open::WRITE,", "RedirKind::Out => open::CREATE | open::WRITE,", "e2e:tests.test_server_shell", None),
    ("sh-input-redirection-given-as-output", "user/src/bin/sh.rs", "                    RedirKind::In => stdin = (files[k][r], rights::READ),", "                    RedirKind::In => stdout = (files[k][r], rights::WRITE),", "e2e:tests.test_server_shell", None),
    ("sh-not-found-status-is-one", "user/src/bin/sh.rs", "session.status = if probe == -2 { 127 } else { 126 };", "session.status = 1;", "e2e:tests.test_server_shell", None),
    ("sh-builtin-allowed-in-pipeline", "user/src/bin/sh.rs", "        if BUILTINS.contains(&words[0]) {\n            message(words[0], b\"a builtin cannot be piped\");", "        if false && BUILTINS.contains(&words[0]) {\n            message(words[0], b\"a builtin cannot be piped\");", "e2e:tests.test_server_shell", None),
    ("sh-builtin-redirection-ignored", "user/src/bin/sh.rs", "            if prepared[0].redirc > 0 {\n                message(words[0], b\"a builtin cannot be redirected\");", "            if false && prepared[0].redirc > 0 {\n                message(words[0], b\"a builtin cannot be redirected\");", "e2e:tests.test_server_shell", None),
    ("sh-syntax-not-validated-first", "user/src/bin/sh.rs", "    if let Err(error) = shparse::validate(line) {", "    if let Err(error) = shparse::validate(b\"\") {", "e2e:tests.test_server_shell", None),
    ("sh-arguments-not-sent", "user/src/bin/sh.rs", "write_all(arguments[k][1], &prepared[k].block[..prepared[k].block_len]);", "write_all(arguments[k][1], b\"\\0\");", "e2e:tests.test_server_shell", None),
    ("sh-child-sees-root-as-cwd", "user/src/bin/sh.rs", "(session.cwd, rights::READ | rights::DUP), (session.root, rights::READ | rights::DUP)],", "(session.root, rights::READ | rights::DUP), (session.root, rights::READ | rights::DUP)],", "e2e:tests.test_server_shell", None),
    ("sh-redirections-opened-after-nothing-checked", "user/src/bin/sh.rs", "            if file < 0 {\n                message(path,", "            if false && file < 0 {\n                message(path,", "e2e:tests.test_server_shell", None),
    ("sh-status-not-reset-by-assignment", "user/src/bin/sh.rs", "                session.status = status;\n                return Flow::Go;", "                return Flow::Go;", "e2e:tests.test_server_shell", None),
    ("sh-killed-status-passed-raw", "user/src/bin/sh.rs", "    if (0..=255).contains(&raw) { raw } else { 137 }", "    raw", "e2e:tests.test_server_shell", None),
    # --- lot 13, after the code review: line reader, stdin, pipes up front, argument errors
    ("sh-nul-accepted", "user/src/bin/sh.rs", "            if text[..len].contains(&0) {", "            if false && text[..len].contains(&0) {", "e2e:tests.test_server_shell", None),
    ("sh-first-stage-reads-the-session", "user/src/bin/sh.rs", "let mut stdin = if k == 0 { (empty[0], rights::READ) } else", "let mut stdin = if k == 0 { (socket, rights::READ) } else", "e2e:tests.test_server_shell", None),
    ("sh-empty-input-keeps-its-write-end", "user/src/bin/sh.rs", "        ready = pipe(&mut empty) == 0;\n        drop_cap(&mut empty[1]);", "        ready = pipe(&mut empty) == 0;", "e2e:tests.test_server_shell", None),
    ("sh-arguments-pipe-keeps-its-write-end", "user/src/bin/sh.rs", "        drop_cap(&mut arguments[k][1]);\n        if !ready {", "        if !ready {", "e2e:tests.test_server_shell", None),
    ("sh-too-long-line-cut-and-run", "user/src/bin/sh.rs", "        Err(LineError::TooLong) => {\n            out(b\"sh: line too long, closing the session\\n\");\n            libivoire::exit(1);\n        }", "        Err(LineError::TooLong) => Some(0),", "e2e:tests.test_server_shell", None),
    ("sh-pipes-leak-when-creation-fails", "user/src/bin/sh.rs", "        message(b\"sh\", b\"cannot create a pipe\");\n        release_all(&mut files, &mut pipes, &mut arguments, &mut empty);", "        message(b\"sh\", b\"cannot create a pipe\");", "e2e:tests.test_server_shell", None),
    ("sh-redirection-limit-ignored", "user/src/bin/sh.rs", "    if total > MAX_REDIRECTIONS {", "    if false && total > MAX_REDIRECTIONS {", "e2e:tests.test_server_shell", None),
    ("shparse-malformed-substitution-not-validated", "user/src/shparse.rs", "                if expand(word.raw(line), &vars, 0, &mut scratch) == Err(ExpandError::BadSubstitution) {", "                if false && expand(word.raw(line), &vars, 0, &mut scratch) == Err(ExpandError::BadSubstitution) {", "host:user:shparse", None),
    ("lib-argument-read-error-means-no-arguments", "user/src/lib.rs", "            let _ = write_all(stdio::STDERR, b\"cannot read the arguments\\n\");\n            exit(2);", "            break;", "normal", None),
    ("lib-root-open-reports-invalid-argument", "user/src/lib.rs", "Some(_) if flags & open::STREAM != 0 => -21,", "Some(_) if flags & open::STREAM != 0 => -22,", "normal", None),
    ("grep-unknown-option-taken-as-pattern", "user/src/bin/grep.rs", "        } else if options && word.len() > 1 && word[0] == b'-' {", "        } else if false && options && word.len() > 1 && word[0] == b'-' {", "normal", None),
    ("grep-double-dash-not-supported", "user/src/bin/grep.rs", "        } else if options && word == b\"--\" {\n            options = false;", "        } else if false && options && word == b\"--\" {\n            options = false;", "normal", None),
    ("wc-dash-is-a-file-name", "user/src/bin/wc.rs", "let file = if name == b\"-\" { stdio::STDIN as i64 }", "let file = if false { stdio::STDIN as i64 }", "normal", None),
    ("sleep-limit-removed", "user/src/bin/sleep.rs", "    if seconds > 3600 {\n        complain(b\"sleep\", b\"too long (3600 seconds at most)\");\n        libivoire::exit(2);\n    }\n", "", "normal", None),
    # --- lot 16a: secondary cores (judged by a boot with four cores)
    ("smp-entry-is-virtual", "kernel/src/smp.rs", "let entry = unsafe { core::ptr::read_volatile(addr_of!(secondary_entry_pa)) };", "let entry = unsafe { core::ptr::read_volatile(addr_of!(secondary_entry_pa)) } | KERNEL_BASE;", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-context-is-virtual", "kernel/src/smp.rs", "let code = psci_cpu_on(conduit, cpus.mpidr[index], entry, record - KERNEL_BASE);", "let code = psci_cpu_on(conduit, cpus.mpidr[index], entry, record);", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-mair-not-copied", "kernel/src/smp.rs", "                mair: live(\"mair\"),", "                mair: 0,", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-tcr-differs", "kernel/src/smp.rs", "                tcr: live(\"tcr\"),", "                tcr: live(\"tcr\") & !(1u64 << 8),", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-vbar-not-set", "kernel/src/arch/aarch64/boot.S", "    ldr x1, [x21, #48]\n    msr vbar_el1, x1\n    isb\n", "    ldr x1, [x21, #48]\n    isb\n", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-cpacr-fp-enabled", "kernel/src/arch/aarch64/boot.S", "    msr cpacr_el1, xzr                 // FP/SIMD trap, as for the boot processor\n    isb\n    ldr x0, =secondary_high", "    mov x1, #0x300000\n    msr cpacr_el1, x1\n    isb\n    ldr x0, =secondary_high", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-wxn-never-set", "kernel/src/arch/aarch64/boot.S", "    ldr x1, [x21, #32]\n    msr sctlr_el1, x1", "    ldr x1, [x21, #32]\n    bic x1, x1, #(1<<19)\n    msr sctlr_el1, x1", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-low-half-kept", "kernel/src/arch/aarch64/boot.S", "    ldr x1, [x21, #40]\n    msr ttbr0_el1, x1", "    ldr x1, [x21, #0]\n    msr ttbr0_el1, x1", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-el0-stack-is-the-el1-stack", "kernel/src/smp.rs", "                sp_el0: stack0.top,", "                sp_el0: stack1.top,", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-el1-stack-is-the-el0-stack", "kernel/src/smp.rs", "                sp_el1: stack1.top,", "                sp_el1: stack0.top,", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-core-index-wrong", "kernel/src/smp.rs", "                index: index as u64,\n                stage: 0,", "                index: 1,\n                stage: 0,", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-second-start-expected-to-succeed", "kernel/src/smp.rs", "== PSCI_ALREADY_ON;", "== 0;", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-hvc-conduit-uses-smc", "kernel/src/smp.rs", "PsciConduit::Hvc => asm!(\"hvc #0\"", "PsciConduit::Hvc => asm!(\"smc #0\"", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-identity-table-is-the-empty-one", "kernel/src/smp.rs", "    let identity = boot_identity_table();", "    let identity = empty_ttbr0;", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-boot-core-listed-twice", "kernel/src/smp.rs", "        if index == boot {\n            continue;\n        }", "        if index == boot && false {\n            continue;\n        }", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    # --- lot 16 (pre): the lock shared by the cores (host, with real threads)
    ("spin-ticket-not-waited", "kernel/src/spin.rs", "        while self.serving.load(Ordering::Acquire) != ticket {\n            pause();\n        }", "        let _ = ticket;", "host:spin", None),
    ("spin-unlock-does-not-advance", "kernel/src/spin.rs", "        self.serving.store(self.serving.load(Ordering::Relaxed).wrapping_add(1), Ordering::Release);", "        self.serving.store(self.serving.load(Ordering::Relaxed), Ordering::Release);", "host:spin", None),
    ("spin-try-lock-steals", "kernel/src/spin.rs", "        let serving = self.serving.load(Ordering::Relaxed);\n        self.next.compare_exchange(serving, serving.wrapping_add(1), Ordering::Acquire, Ordering::Relaxed).is_ok()", "        self.next.fetch_add(1, Ordering::Acquire);\n        true", "host:spin", None),
    ("spin-recursive-nesting-not-counted", "kernel/src/spin.rs", "        if self.owner.load(Ordering::Relaxed) == me {\n            self.depth.store(self.depth.load(Ordering::Relaxed) + 1, Ordering::Relaxed);\n            return;\n        }\n        self.ticket.lock(pause);", "        self.ticket.lock(pause);", "host:spin", None),
    ("spin-unlock-by-a-stranger-accepted", "kernel/src/spin.rs", "        if self.owner.load(Ordering::Relaxed) != me || self.depth.load(Ordering::Relaxed) == 0 {\n            return Err(());\n        }\n        let depth", "        let depth", "host:spin", None),
    ("spin-inner-unlock-releases", "kernel/src/spin.rs", "        if depth == 0 {\n            self.owner.store(NO_OWNER, Ordering::Relaxed);\n            self.ticket.unlock();\n            return Ok(true);\n        }", "        if true {\n            self.owner.store(NO_OWNER, Ordering::Relaxed);\n            self.ticket.unlock();\n            return Ok(depth == 0);\n        }", "host:spin", None),
    ("spin-bounded-names-nobody", "kernel/src/spin.rs", "        Err(self.owner.load(Ordering::Relaxed))\n    }", "        Err(NO_OWNER)\n    }", "host:spin", None),
    ("spin-release-all-forgets-the-depth", "kernel/src/spin.rs", "        let depth = self.depth.load(Ordering::Relaxed);\n        self.depth.store(0, Ordering::Relaxed);\n        self.owner.store(NO_OWNER, Ordering::Relaxed);\n        self.ticket.unlock();\n        Ok(depth)", "        self.depth.store(0, Ordering::Relaxed);\n        self.owner.store(NO_OWNER, Ordering::Relaxed);\n        self.ticket.unlock();\n        Ok(1)", "host:spin", None),
    ("spin-release-all-keeps-the-lock", "kernel/src/spin.rs", "        self.owner.store(NO_OWNER, Ordering::Relaxed);\n        self.ticket.unlock();\n        Ok(depth)", "        self.owner.store(NO_OWNER, Ordering::Relaxed);\n        Ok(depth)", "host:spin", None),
    ("spin-restore-forgets-the-depth", "kernel/src/spin.rs", "        self.depth.store(depth, Ordering::Relaxed);\n    }\n}", "        self.depth.store(1, Ordering::Relaxed);\n    }\n}", "host:spin", None),
    ("spin-force-unlock-leaves-the-queue", "kernel/src/spin.rs", "        let next = self.ticket.next.load(Ordering::Relaxed);\n        self.ticket.serving.store(next, Ordering::Release);", "        self.ticket.unlock();", "host:spin", None),
    ("spin-is-locked-inverted", "kernel/src/spin.rs", "        self.next.load(Ordering::Relaxed) != self.serving.load(Ordering::Relaxed)", "        self.next.load(Ordering::Relaxed) == self.serving.load(Ordering::Relaxed)", "host:spin", None),
    # --- lot 16 (pre): per-core identity, emergency stacks, faults taken on secondaries, console lock
    # --- lot 16c-1: the scheduler model for several cores (judged by its host tests) ---
    ("smp-sched-pinning-ignored", SCORE, "        pinned == ANY_CORE || pinned as usize == c\n", "        let _ = (pinned, c);\n        true\n", "host:sched_core", None),
    ("smp-sched-falls-back-to-idle-0", SCORE, "self.take_ready(c).unwrap_or(Self::idle_of(c))", "self.take_ready(c).unwrap_or(IDLE)", "host:sched_core", None),
    ("smp-sched-current-of-core-0", SCORE, "    pub fn current(&self, c: usize) -> Tid {\n        self.current[c]", "    pub fn current(&self, c: usize) -> Tid {\n        let _ = c;\n        self.current[0]", "host:sched_core", None),
    ("smp-sched-ready-tail-not-moved", SCORE, "        if self.ready.tail == at {\n            self.ready.tail = before;\n        }\n", "", "host:sched_core", None),
    ("smp-sched-only-idle-0-is-idle", SCORE, "        tid == IDLE || (tid as usize > N - C && (tid as usize) < N)", "        tid == IDLE", "host:sched_core", None),
    ("smp-sched-idle-queued-on-yield", SCORE, "        if Self::is_idle(prev) {\n            self.slots[prev as usize].state = State::Ready;\n        } else {", "        if false {\n        } else {", "host:sched_core", None),
    ("smp-sched-tick-ignores-pinning", SCORE, "        self.has_ready_for(c)\n    }\n\n    /// The current thread of core", "        !self.ready.is_empty()\n    }\n\n    /// The current thread of core", "host:sched_core", None),
    ("smp-depth-kernel-thread-starts-at-0", SCORE, "            Kind::Kernel => Slot { pinned: 0, depth: 1, ..EMPTY },", "            Kind::Kernel => Slot { pinned: 0, depth: 0, ..EMPTY },", "host:sched_core", None),
    ("smp-depth-not-saved-at-swap", SCORE, "        self.slots[previous as usize].depth = held - 1;\n", "", "host:sched_core", None),
    ("smp-depth-off-by-one", SCORE, "        Some(self.slots[next as usize].depth + 1)", "        Some(self.slots[next as usize].depth)", "host:sched_core", None),
    ("smp-depth-zero-entry-accepted", SCORE, "        if held == 0 || c >= C || self.current[c] != next {", "        if c >= C || self.current[c] != next {", "host:sched_core", None),
    # --- lot 16c-1b: follow-up checks ---
    ("smp-sched-tick-drains-on-core-0-only", SCORE, "        while self.sleepers != NONE && (now.wrapping_sub(", "        while c == 0 && self.sleepers != NONE && (now.wrapping_sub(", "host:sched_core", None),
    ("smp-depth-saves-the-entry-level", SCORE, "        self.slots[previous as usize].depth = held - 1;\n", "        self.slots[previous as usize].depth = held;\n", "host:sched_core", None),
    ("smp-sched-kernel-thread-unpinned", SCORE, "Kind::Kernel => Slot { pinned: 0, depth: 1, ..EMPTY },", "Kind::Kernel => Slot { pinned: ANY_CORE, depth: 1, ..EMPTY },", "host:sched_core", None),
    ("smp-sched-boot-context-unpinned", SCORE, "State::Running, pinned: c as u8, depth: 1, ..EMPTY", "State::Running, pinned: ANY_CORE, depth: 1, ..EMPTY", "host:sched_core", None),
    ("smp-sched-middle-of-queue-not-unlinked", SCORE, "            self.slots[before as usize].next = next;\n        }\n        if self.ready.tail == at {", "            let _ = next;\n        }\n        if self.ready.tail == at {", "host:sched_core", None),
    ("smp-sched-bring-up-a-running-core", SCORE, "if c == 0 || c >= C || self.current[c] != NONE || self.slots[idle as usize].state != State::Ready {", "if c == 0 || c >= C || self.slots[idle as usize].state != State::Ready {", "host:sched_core", None),
    ("smp-sched-core-of-none", SCORE, "position(|&t| t == tid && t != NONE)", "position(|&t| t == tid)", "host:sched_core", None),
    ("smp-sched-idle-of-core-1-sleeps", SCORE, "        if Self::is_idle(prev) || prev == NONE {\n            return None;\n        }\n        self.slots[prev as usize].state = State::Sleeping;", "        if prev == IDLE || prev == NONE {\n            return None;\n        }\n        self.slots[prev as usize].state = State::Sleeping;", "host:sched_core", None),
    ("smp-sched-idle-of-core-1-exits", SCORE, "        if Self::is_idle(prev) || prev == NONE {\n            return None;\n        }\n        self.slots[prev as usize].state = State::Zombie;", "        if prev == IDLE || prev == NONE {\n            return None;\n        }\n        self.slots[prev as usize].state = State::Zombie;", "host:sched_core", None),
    ("smp-depth-user-leaves-holding-the-lock", SCORE, "(keeps_no_lock && held != 1)", "(keeps_no_lock && false)", "host:sched_core", None),
    ("smp-depth-next-not-checked", SCORE, "        if held == 0 || c >= C || self.current[c] != next {", "        if held == 0 || c >= C {", "host:sched_core", None),
    ("smp-sched-yield-on-a-core-that-is-down", SCORE, "        if prev == NONE {\n            return (NONE, NONE);\n        }\n", "", "host:sched_core", None),
    ("spin-set-depth-zero-keeps-the-lock", "kernel/src/spin.rs", "            self.owner.store(NO_OWNER, Ordering::Relaxed);\n            self.ticket.unlock();\n        } else {", "            self.owner.store(NO_OWNER, Ordering::Relaxed);\n        } else {", "host:spin", None),
    ("spin-set-depth-by-a-stranger", "kernel/src/spin.rs", "    pub fn set_depth(&self, me: u32, depth: u32) -> Result<(), ()> {\n        if self.owner.load(Ordering::Relaxed) != me || self.depth.load(Ordering::Relaxed) == 0 {\n            return Err(());\n        }\n", "    pub fn set_depth(&self, me: u32, depth: u32) -> Result<(), ()> {\n", "host:spin", None),
    ("spin-set-depth-ignored", "kernel/src/spin.rs", "            self.depth.store(depth, Ordering::Relaxed);\n        }\n        Ok(())", "            let _ = depth;\n        }\n        Ok(())", "host:spin", None),
    # --- lot 16c-2a: the kernel lock on the boot core (judged by the full boot: `kernel_exit` checks the depth at every eret) ---
    ("klock-guard-removed-from-entry-macro", VECTORS, "    SAVE_FRAME\n    bl kernel_enter\n", "    SAVE_FRAME\n", "normal", None),
    ("klock-exit-removed-from-entry-macro", VECTORS, "    mov x0, sp\n    bl kernel_exit\n", "", "normal", None),
    ("klock-depth-not-set-at-switch", SCHED, "        if KLOCK.set_depth(klock::me(), depth).is_err() {\n            crate::fatal_panic(\"klock_switch_not_owner\");\n        }\n", "", "normal", None),
    ("klock-resume-depth-not-updated-at-switch", SCHED, "        klock::set_resume_depth(BOOT_CORE, depth - 1);\n", "", "normal", None),
    ("klock-init-without-lock", SCHED, "        KLOCK.lock(klock::me(), core::hint::spin_loop);\n        klock::set_resume_depth(BOOT_CORE, 1);\n", "        klock::set_resume_depth(BOOT_CORE, 1);\n", "normal", None),
    ("klock-idle-reaps-without-lock", SCHED, "        KLOCK.lock(klock::me(), core::hint::spin_loop);\n        reap_detached();\n        if KLOCK.unlock(klock::me()) != Ok(true) {\n            crate::fatal_panic(\"klock_idle\");\n        }\n", "        reap_detached();\n", "normal", None),
    ("klock-idle-keeps-lock-during-wfi", SCHED, "        if KLOCK.unlock(klock::me()) != Ok(true) {\n            crate::fatal_panic(\"klock_idle\");\n        }\n", "", "normal", None),
    ("klock-console-without-irq-save", "kernel/src/drivers/pl011.rs", "    let saved = crate::arch::irq_save();\n    let me = crate::smp::core_id();\n    LOCK.lock(me, core::hint::spin_loop);\n    let result = body();\n    let _ = LOCK.unlock(me);\n    crate::arch::irq_restore(saved);", "    let me = crate::smp::core_id();\n    LOCK.lock(me, core::hint::spin_loop);\n    let result = body();\n    let _ = LOCK.unlock(me);", "normal", None),
    ("klock-secondaries-participate", "kernel/src/klock.rs", "    boot == UNSET || boot == me()\n", "    let _ = boot;\n    true\n", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    # after the code review of 16c-2a: the kind oracle in kernel_exit catches a consistent error of the depth bookkeeping
    ("klock-kernel-thread-starts-at-0", SCORE, "Kind::Kernel => Slot { pinned: 0, depth: 1, ..EMPTY },", "Kind::Kernel => Slot { pinned: 0, depth: 0, ..EMPTY },", "normal", None),
    ("klock-switch-depth-one-too-deep", SCHED, "        if KLOCK.set_depth(klock::me(), depth).is_err() {\n            crate::fatal_panic(\"klock_switch_not_owner\");\n        }\n        klock::set_resume_depth(BOOT_CORE, depth - 1);", "        if KLOCK.set_depth(klock::me(), depth + 1).is_err() {\n            crate::fatal_panic(\"klock_switch_not_owner\");\n        }\n        klock::set_resume_depth(BOOT_CORE, depth);", "normal", None),
    ("klock-boot-core-not-noted", MAIN, "    klock::note_boot_core();\n", "", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    # (not testable, declared: init taking the lock after its critical section -- an IRQ cannot be forced into that window;
    #  zeroing TPIDR_EL1 in boot.S -- QEMU resets it to 0; the idle thread's irq_save around its lock -- a window of a few
    #  instructions; dropping `to_el0 && held != 0` -- implied by the exact and kind checks while the bookkeeping is right.)
    ("smp-console-lock-removed", "kernel/src/drivers/pl011.rs", "    LOCK.lock(me, core::hint::spin_loop);\n    let result = body();\n    let _ = LOCK.unlock(me);\n    crate::arch::irq_restore(saved);\n    result", "    let _ = me;\n    let result = body();\n    crate::arch::irq_restore(saved);\n    result", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-emergency-stack-not-installed", "kernel/src/smp.rs", "install_percpu(i, stacks.emergency.1, stacks.el1.1, stacks.el0.1);", "install_percpu(i, 0, stacks.el1.1, stacks.el0.1);", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-emergency-stack-is-the-boot-cores", "kernel/src/arch/aarch64/vectors.S", "    mrs x9, tpidr_el1\n    cbz x9, 1f", "    mov x9, xzr\n    cbz x9, 1f", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-fault-reported-for-the-wrong-core", "kernel/src/smp.rs", "[vector, esr, elr, far, cpu.core_id, crate::arch::sp()]", "[vector, esr, elr, far, 0, crate::arch::sp()]", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("smp-exception-stack-not-reset-on-restart", "kernel/src/arch/aarch64/boot.S", "    ldr x1, [x0, #16]\n    msr spsel, #1\n    mov sp, x1\n    msr spsel, #0\n    ldr x1, [x0, #24]", "    ldr x1, [x0, #16]\n    msr spsel, #0\n    ldr x1, [x0, #24]", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    # --- lot 14a: head tail sort uniq cut tr tee cp mv rm mkdir stat (pure modules: host; programs and glue: the tools2_contract self-test)
    ("filters-count-overflow-wraps", "user/src/filters.rs", "value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?", "value.wrapping_mul(10).wrapping_add(u32::from(byte - b'0'))", "host:user:filters", None),
    ("filters-count-prefix-too-narrow", "user/src/filters.rs", "let pad = 7usize.saturating_sub(len);", "let pad = 6usize.saturating_sub(len);", "host:user:filters", None),
    ("tail-oldest-never-evicted", "user/src/filters.rs", "        if self.count == self.keep {\n            let oldest", "        if self.count > self.keep {\n            let oldest", "host:user:filters", None),
    ("tail-byte-limit-off-by-one", "user/src/filters.rs", "if self.used + line.len() > TAIL_BYTES {", "if self.used + line.len() >= TAIL_BYTES {", "host:user:filters", None),
    ("tail-line-limit-off-by-one", "user/src/filters.rs", "if keep as usize > TAIL_LINES {", "if keep as usize >= TAIL_LINES {", "host:user:filters", None),
    ("tail-ring-start-not-advanced", "user/src/filters.rs", "self.first = (self.first + 1) % TAIL_LINES;", "self.first = self.first;", "host:user:filters", None),
    ("tail-too-big-silent", "user/src/filters.rs", "return Err(TailError::TooBig);", "return Ok(());", "host:user:filters", None),
    ("tail-keep-zero-keeps-one", "user/src/filters.rs", "        if self.keep == 0 {\n            return Ok(());\n        }\n", "", "host:user:filters", None),
    ("uniq-count-not-incremented", "user/src/filters.rs", "            self.count += 1;\n            return Ok(());", "            return Ok(());", "host:user:filters", None),
    ("uniq-prefix-taken-for-equal", "user/src/filters.rs", "&self.previous[..self.len] == line", "line.starts_with(&self.previous[..self.len])", "host:user:filters", None),
    ("uniq-last-group-lost", "user/src/filters.rs", "            emit(&self.previous[..self.len], self.count);\n            self.have = false;", "            self.have = false;", "host:user:filters", None),
    ("uniq-finish-twice-emits-twice", "user/src/filters.rs", "            self.have = false;\n        }\n    }\n}\n\n// ---------------------------------------------------------------- cut", "        }\n    }\n}\n\n// ---------------------------------------------------------------- cut", "host:user:filters", None),
    ("ranges-zero-accepted", "user/src/filters.rs", "            if low == 0 || high == 0 {", "            if false {", "host:user:filters", None),
    ("ranges-backwards-accepted", "user/src/filters.rs", "            if low > high {", "            if false {", "host:user:filters", None),
    ("ranges-open-end-bounded", "user/src/filters.rs", "let high = if right.is_empty() { u32::MAX }", "let high = if right.is_empty() { 1000 }", "host:user:filters", None),
    ("ranges-limit-off-by-one", "user/src/filters.rs", "            if ranges.count == MAX_RANGES {", "            if ranges.count + 1 == MAX_RANGES {", "host:user:filters", None),
    ("cut-only-delimited-ignored", "user/src/filters.rs", "                if only_delimited {\n                    return None;", "                if false {\n                    return None;", "host:user:filters", None),
    ("cut-fields-joined-without-delimiter", "user/src/filters.rs", "                    if wrote {\n                        out[n] = delimiter;", "                    if false {\n                        out[n] = delimiter;", "host:user:filters", None),
    ("cut-chars-are-bytes", "user/src/filters.rs", "                if b & 0xC0 != 0x80 {\n                    index += 1;", "                if true {\n                    index += 1;", "host:user:filters", None),
    ("cut-bytes-zero-based", "user/src/filters.rs", "for (i, &b) in line.iter().enumerate() {\n                if ranges.contains(i as u32 + 1) {", "for (i, &b) in line.iter().enumerate() {\n                if ranges.contains(i as u32) {", "host:user:filters", None),
    ("cut-fields-zero-based", "user/src/filters.rs", "for (i, field) in line.split(|&b| b == delimiter).enumerate() {\n                if ranges.contains(i as u32 + 1) {", "for (i, field) in line.split(|&b| b == delimiter).enumerate() {\n                if ranges.contains(i as u32) {", "host:user:filters", None),
    ("tr-escape-n-is-tab", "user/src/filters.rs", "Some(b'n') => Ok((b'\\n', at + 2)),", "Some(b'n') => Ok((b'\\t', at + 2)),", "host:user:filters", None),
    ("tr-octal-over-377-wraps", "user/src/filters.rs", "            if value > 255 {\n                return Err(TrError::BadEscape);", "            if value > 256 {\n                return Err(TrError::BadEscape);", "host:user:filters", None),
    ("tr-backwards-range-accepted", "user/src/filters.rs", "            if last < first {", "            if false {", "host:user:filters", None),
    ("tr-range-set-limit-off-by-one", "user/src/filters.rs", "            for b in first..=last {\n                if n == SET_MAX {", "            for b in first..=last {\n                if n + 1 == SET_MAX {", "host:user:filters", None),
    ("tr-single-set-limit-off-by-one", "user/src/filters.rs", "        } else {\n            if n == SET_MAX {", "        } else {\n            if n + 1 == SET_MAX {", "host:user:filters", None),
    ("tr-short-set2-wraps-around", "user/src/filters.rs", "tr.map[c as usize] = b[i.min(blen - 1)];", "tr.map[c as usize] = b[i % blen];", "host:user:filters", None),
    ("tr-squeeze-set-always-set1", "user/src/filters.rs", "let (squeezed, squeezed_len) = if set2.is_some() { (&b, blen) } else { (&a, alen) };", "let (squeezed, squeezed_len) = (&a, alen);", "host:user:filters", None),
    ("tr-delete-with-set2-accepted", "user/src/filters.rs", "            if set2.is_some() && !squeeze {\n                return Err(TrError::ExtraSet);", "            if false {\n                return Err(TrError::ExtraSet);", "host:user:filters", None),
    ("tr-squeeze-forgets-last", "user/src/filters.rs", "        self.last = Some(out);", "        self.last = None;", "host:user:filters", None),
    ("tr-missing-set2-accepted", "user/src/filters.rs", "        } else if !squeeze {\n            return Err(TrError::MissingSet);", "        } else if false {\n            return Err(TrError::MissingSet);", "host:user:filters", None),
    ("tr-delete-ignored", "user/src/filters.rs", "        if self.delete[byte as usize] {\n            return None;", "        if false {\n            return None;", "host:user:filters", None),
    ("sort-merge-unstable", "user/src/sortbuf.rs", "if compare(self.line(r), self.line(l), options, last_resort) == Ordering::Less {", "if compare(self.line(r), self.line(l), options, last_resort) != Ordering::Greater {", "host:user:sortbuf", None),
    ("sort-numeric-ties-not-broken-by-bytes", "user/src/sortbuf.rs", "    if order == Ordering::Equal && options.numeric && last_resort {", "    if false && order == Ordering::Equal && options.numeric && last_resort {", "host:user:sortbuf", None),
    ("sort-reverse-ignored", "user/src/sortbuf.rs", "    if options.reverse { order.reverse() } else { order }", "    order", "host:user:sortbuf", None),
    ("sort-unique-uses-last-resort", "user/src/sortbuf.rs", "compare(self.line(p), self.line(index), options, false) == Ordering::Equal", "compare(self.line(p), self.line(index), options, true) == Ordering::Equal", "host:user:sortbuf", None),
    ("sort-line-limit-off-by-one", "user/src/sortbuf.rs", "        if self.count == SORT_LINES {", "        if self.count + 1 == SORT_LINES {", "host:user:sortbuf", None),
    ("sort-byte-limit-off-by-one", "user/src/sortbuf.rs", "if self.used + line.len() > SORT_BYTES {", "if self.used + line.len() >= SORT_BYTES {", "host:user:sortbuf", None),
    ("sort-numeric-key-wraps", "user/src/sortbuf.rs", "magnitude.saturating_mul(10).saturating_add(", "magnitude.wrapping_mul(10).wrapping_add(", "host:user:sortbuf", None),
    ("sort-numeric-sign-lost", "user/src/sortbuf.rs", "if negative { -i128::from(magnitude) }", "if false { -i128::from(magnitude) }", "host:user:sortbuf", None),
    ("sort-merge-drops-right-run", "user/src/sortbuf.rs", "                while right < to {", "                while false {", "host:user:sortbuf", None),
    ("sort-unique-keeps-all", "user/src/sortbuf.rs", "            if options.unique {\n                if let Some(p) = previous {", "            if false && options.unique {\n                if let Some(p) = previous {", "host:user:sortbuf", None),
    ("fsutil-basename-takes-first-component", "user/src/fsutil.rs", "match trimmed.iter().rposition(|&b| b == b'/') {\n        Some(at) => &trimmed[at + 1..],", "match trimmed.iter().position(|&b| b == b'/') {\n        Some(at) => &trimmed[at + 1..],", "host:user:fsutil", None),
    ("fsutil-join-limit-off-by-one", "user/src/fsutil.rs", "    if total > PATH_MAX {", "    if total >= PATH_MAX {", "host:user:fsutil", None),
    ("fsutil-join-doubles-the-root-slash", "user/src/fsutil.rs", "let separator = !(dir.is_empty() || dir == b\"/\");", "let separator = !dir.is_empty();", "host:user:fsutil", None),
    ("fsutil-prefix-keeps-dot", "user/src/fsutil.rs", "if &self.path[start..self.at] != b\".\" {", "if true {", "host:user:fsutil", None),
    ("fsutil-stat-singular-for-zero", "user/src/fsutil.rs", "put(if size == 1 { one } else { many }, out);", "put(if size == 0 { one } else { many }, out);", "host:user:fsutil", None),
    ("fsutil-stat-links-never-plural", "user/src/fsutil.rs", "put(if links == 1 { b\" link\" } else { b\" links\" }, out);", "put(b\" link\", out);", "host:user:fsutil", None),
    ("fsutil-trim-removes-the-root", "user/src/fsutil.rs", "while end > 1 && path[end - 1] == b'/' {", "while end > 0 && path[end - 1] == b'/' {", "host:user:fsutil", None),
    ("head-one-line-too-many", "user/src/bin/head.rs", "    while shown < count {", "    while shown <= count {", "normal", None),
    ("head-long-line-passes", "user/src/bin/head.rs", "Err(LineError::TooLong) => return Err(b\"line too long\"),", "Err(LineError::TooLong) => return Ok(()),", "normal", None),
    ("head-blank-line-before-first-header", "user/src/bin/head.rs", "(headers == 0 || write_all(", "(false || write_all(", "normal", None),
    ("head-unknown-option-is-a-file", "user/src/bin/head.rs", "        } else if options && word.len() > 1 && word[0] == b'-' {", "        } else if false && options && word.len() > 1 && word[0] == b'-' {", "normal", None),
    ("tail-line-limit-clamped-silently", "user/src/bin/tail.rs", "let mut kept = match TailBuf::new(count) {", "let mut kept = match TailBuf::new(count.min(256)) {", "normal", None),
    ("tail-too-big-error-dropped", "user/src/bin/tail.rs", "if kept.push(line) == Err(TailError::TooBig) {", "if kept.push(line) == Err(TailError::TooBig) && false {", "normal", None),
    ("tail-buffer-kept-between-files", "user/src/bin/tail.rs", "    kept.clear();\n", "", "normal", None),
    ("sort-unreadable-file-skipped", "user/src/bin/sort.rs", "        if file < 0 {\n            fail(name, fsops::describe(file));\n        }", "        if file < 0 {\n            continue;\n        }", "normal", None),
    ("sort-reverse-option-ignored", "user/src/bin/sort.rs", "b'r' => options.reverse = true,", "b'r' => {}", "normal", None),
    ("sort-too-big-silent", "user/src/bin/sort.rs", "Err(SortError::TooBig) => return Err(b\"input too large (65536 bytes at most)\"),", "Err(SortError::TooBig) => {}", "normal", None),
    ("sort-too-many-lines-silent", "user/src/bin/sort.rs", "Err(SortError::TooManyLines) => return Err(b\"too many lines (2048 at most)\"),", "Err(SortError::TooManyLines) => {}", "normal", None),
    ("uniq-repeated-only-shows-singles", "user/src/bin/uniq.rs", "if (only_repeated && count < 2) ||", "if (only_repeated && count < 1) ||", "normal", None),
    ("uniq-count-prefix-dropped", "user/src/bin/uniq.rs", "let n = if counts { put_count_prefix(count, &mut prefix) } else { 0 };", "let n = 0;", "normal", None),
    ("uniq-repeated-and-single-both-allowed", "user/src/bin/uniq.rs", "    if only_repeated && only_single {", "    if false && only_repeated && only_single {", "normal", None),
    ("uniq-second-input-ignored", "user/src/bin/uniq.rs", "            usage(b\"one input only\");", "            let _ = word;", "normal", None),
    ("cut-only-delimited-not-passed", "user/src/bin/cut.rs", "cut_line(mode, ranges, only_delimited, line, &mut out)", "cut_line(mode, ranges, false, line, &mut out)", "normal", None),
    ("cut-delimiter-without-fields-accepted", "user/src/bin/cut.rs", "    if kind != b'f' && (explicit_delimiter || only_delimited) {", "    if false && kind != b'f' && (explicit_delimiter || only_delimited) {", "normal", None),
    ("cut-two-modes-accepted", "user/src/bin/cut.rs", "\n                if kind.is_some() {\n                    usage(b\"only one of -b, -c, -f\");\n                }\n                kind = Some(letter);", "\n                kind = Some(letter);", "normal", None),
    ("tr-unknown-option-ignored", "user/src/bin/tr.rs", "                    _ => {\n                        complain(word, b\"unknown option (tr [-d] [-s] SET1 [SET2])\");\n                        libivoire::exit(2);\n                    }", "                    _ => {}", "normal", None),
    ("tr-last-byte-of-each-chunk-lost", "user/src/bin/tr.rs", "if !write_all(stdio::STDOUT, &output[..n]) {", "if !write_all(stdio::STDOUT, &output[..n.min(255)]) {", "normal", None),
    ("tee-files-not-emptied", "user/src/bin/tee.rs", " | if append { open::APPEND } else { open::TRUNC };", " | if append { open::APPEND } else { 0 };", "normal", None),
    ("tee-append-ignored", "user/src/bin/tee.rs", " | if append { open::APPEND } else { open::TRUNC };", " | open::TRUNC;", "normal", None),
    ("tee-failed-open-stops-the-copy", "user/src/bin/tee.rs", "            complain(names[i], fsops::describe(file));\n            status = 1;", "            complain(names[i], fsops::describe(file));\n            libivoire::exit(1);", "normal", None),
    ("tee-too-many-files-ignored", "user/src/bin/tee.rs", "            complain(b\"tee\", b\"too many files (4 at most)\");\n            libivoire::exit(2);", "            let _ = word;", "normal", None),
    ("stat-error-status-lost", "user/src/bin/stat.rs", "                complain(name, fsops::describe(errno));\n                status = 1;", "                complain(name, fsops::describe(errno));", "normal", None),
    ("mkdir-p-accepts-a-file-in-the-way", "user/src/bin/mkdir.rs", "if made == EEXIST && fsops::is_dir(prefix) {", "if made == EEXIST {", "normal", None),
    ("mkdir-p-goes-on-after-an-error", "user/src/bin/mkdir.rs", "else { fsops::describe(made) });\n        return false;", "else { fsops::describe(made) });\n        continue;", "normal", None),
    ("mkdir-always-creates-parents", "user/src/bin/mkdir.rs", "        if parents {\n            if !make_all(name) {", "        if true {\n            if !make_all(name) {", "normal", None),
    ("rm-directory-removed-without-d", "user/src/bin/rm.rs", "Ok([2, ..]) if !directories => {", "Ok([2, ..]) if false => {", "normal", None),
    ("rm-force-hides-removal-errors", "user/src/bin/rm.rs", "        if removed < 0 {\n            complain(name, fsops::describe(removed));", "        if removed < 0 && !force {\n            complain(name, fsops::describe(removed));", "normal", None),
    ("rm-force-does-not-forgive-a-missing-name", "user/src/bin/rm.rs", "Err(fsops::ENOENT) if force => continue,", "Err(fsops::ENOENT) if false => continue,", "normal", None),
    ("rm-without-names-succeeds", "user/src/bin/rm.rs", "        complain(b\"rm\", b\"usage: rm [-f] [-d] files...\");\n        libivoire::exit(2);", "        libivoire::exit(0);", "normal", None),
    ("cp-target-not-cut-to-length", "user/src/fsops.rs", "    let cut = ftruncate(target, offset);\n    if cut < 0 { Err((Side::Target, cut)) } else { Ok(()) }", "    let _ = offset;\n    Ok(())", "normal", None),
    ("cp-target-emptied-before-copy", "user/src/fsops.rs", "    let mut target = open_node(dst, open::WRITE);", "    let mut target = open_node(dst, open::WRITE | open::TRUNC);", "normal", None),
    ("cp-failed-copy-leaves-its-new-target", "user/src/fsops.rs", "    if result.is_err() && created {", "    if false && result.is_err() && created {", "normal", None),
    ("cp-copy-offset-stuck", "user/src/fsops.rs", "        offset += got as u64;", "        offset += 1;", "normal", None),
    ("cp-into-directory-not-detected", "user/src/bin/cp.rs", "let into_directory = fsops::is_dir(target);", "let into_directory = false;", "normal", None),
    ("cp-several-sources-into-a-file", "user/src/bin/cp.rs", "    if sources.len() > 1 && !into_directory {", "    if false && sources.len() > 1 && !into_directory {", "normal", None),
    ("cp-directory-copy-keeps-the-whole-path", "user/src/bin/cp.rs", "let name = fsutil::basename(source);", "let name = source;", "normal", None),
    ("cp-source-error-blamed-on-target", "user/src/bin/cp.rs", "complain(if side == Side::Source { source } else { destination }, fsops::describe(errno));", "complain(destination, fsops::describe(errno));", "normal", None),
    ("mv-source-removed-after-a-failed-copy", "user/src/bin/mv.rs", "            status = 1;\n            continue; // the source stays", "            status = 1;", "normal", None),
    ("mv-same-file-not-checked", "user/src/bin/mv.rs", "match fsops::same_file(source, destination) {", "match Ok::<bool, i64>(false) {", "normal", None),
    ("mv-source-not-removed", "user/src/bin/mv.rs", "let removed = fsops::remove(source);", "let removed = 0;", "normal", None),
    ("mv-directory-moved", "user/src/bin/mv.rs", "            Ok([2, ..]) => {\n                complain(source, b\"is a directory (mv moves files only)\");", "            Ok([2, ..]) if false => {\n                complain(source, b\"is a directory (mv moves files only)\");", "normal", None),
    ("fsops-same-file-probe-not-undone", "user/src/fsops.rs", "let restored = ftruncate(target, own[1]);", "let restored = 0;", "normal", None),
    ("fsops-same-file-never-detected", "user/src/fsops.rs", "    Ok(after[1] != before[1])", "    Ok(false)", "normal", None),
    ("fsops-absolute-path-uses-cwd", "user/src/fsops.rs", "        Some(rest) => (stdio::ROOT, rest),", "        Some(rest) => (stdio::CWD, rest),", "normal", None),
    ("fsops-exists-error-unnamed", "user/src/fsops.rs", "-17 => b\"file exists\",", "-17 => b\"error\",", "normal", None),
    ("fsops-not-empty-error-unnamed", "user/src/fsops.rs", "-39 => b\"directory not empty\",", "-39 => b\"error\",", "normal", None),
    # (sh-all-commands-may-write -- giving every command a writable directory -- cannot be told apart by a test: no command here tries to write without needing to. Least privilege is by construction, not by test.)
    ("sh-writers-get-no-write-access", "user/src/bin/sh.rs", "let dir_rights = if WRITERS.contains(&words[0]) { rights::READ | rights::WRITE | rights::DUP } else { rights::READ | rights::DUP };", "let dir_rights = rights::READ | rights::DUP;", "e2e:tests.test_server_shell", None),
    # --- lot 16b: software interrupts between cores
    ("ipi-sent-to-every-other-core", "kernel/src/drivers/gicv2.rs", "    distributor_write(GICD_SGIR, (targets << 16) | id);", "    distributor_write(GICD_SGIR, (1 << 24) | id);", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("ipi-end-of-interrupt-missing", "kernel/src/smp.rs", "    crate::drivers::gicv2::end_of_interrupt(raw);\n    true\n}", "    true\n}", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("ipi-number-not-recorded", "kernel/src/smp.rs", "        IPI_LAST[cpu.index as usize].store(u64::from(id), Ordering::Relaxed);\n", "", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("ipi-interrupts-left-masked-on-secondaries", "kernel/src/smp.rs", "    unsafe { asm!(\"msr daifclr, #2\", options(nomem, nostack)) };\n    loop {", "    loop {", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("ipi-target-of-the-next-core", "kernel/src/smp.rs", "let target = GIC_TARGET.get(index).map_or(0, |t| t.load(Ordering::Acquire));", "let target = GIC_TARGET.get(index + 1).map_or(0, |t| t.load(Ordering::Acquire));", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("ipi-every-core-claims-the-first-interface", "kernel/src/drivers/gicv2.rs", "    distributor_read(GICD_ITARGETSR0) & 0xff\n}", "    1\n}", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("ipi-count-not-incremented", "kernel/src/smp.rs", "        IPI_COUNT[cpu.index as usize].fetch_add(1, Ordering::Release);\n", "", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
    ("ipi-stray-interrupts-ignored", "kernel/src/smp.rs", "        STRAY_IRQ.fetch_add(1, Ordering::Relaxed);\n", "        let _ = &STRAY_IRQ;\n", "e2e:tests.test_smp.Smp.test_four_cores_multithreaded", None),
]


# Mutants only real silicon can reject (TCG does not model the caches): judged by the HVF profile (`--hvf`).
HVF_MUTATIONS = [
    ("hvf-icache-ic-ivau-omitted", ASPACE, 'asm!("ic ivau, {l}", l = in(reg) line, options(nostack));', 'asm!("nop // {l}", l = in(reg) line, options(nostack));', "normal", None),
    ("hvf-icache-sync-omitted-in-loader", LOADER, "                aspace::sync_icache(frame);", "                let _ = frame;", "normal", None),
    ("hvf-icache-sync-omitted-in-patch", UACCESS, "        crate::aspace::sync_icache(page);", "        let _ = page;", "normal", None),
]


def host_module_rejects(module, tools):
    import subprocess
    import tempfile
    from pathlib import Path
    with tempfile.TemporaryDirectory() as directory:
        binary = Path(directory) / module
        built = subprocess.run([tools["compiler"], "--edition", "2024", "--test", str(ROOT / (f"user/src/{module[5:]}.rs" if module.startswith("user:") else f"kernel/src/{module}.rs")), "-o", str(binary)],
                               capture_output=True, text=True)
        if built.returncode:
            return "mutant does not compile: " + built.stderr[-200:]
        try:
            # well above the slowest healthy run (the 2-core exploration of sched_core: ~85 s unoptimised in a reference run), so that a
            # timeout means a real hang and never hides a mutant that only made the tests slower
            ran = subprocess.run([str(binary)], capture_output=True, text=True, timeout=400)
        except subprocess.TimeoutExpired:
            return "host unit tests hang (a lock that never opens, or never closes)"
        return None if ran.returncode == 0 else "host unit tests fail: " + "; ".join(l for l in ran.stdout.splitlines() if l.startswith("test ") and "FAILED" in l)[:300]


def run_one(name, path, old, new, scenario, fragment, tools, qemu, extra=(), hvf=False):
    edits = [(path, old, new), *extra]
    originals = {}
    for file, before, _ in edits:
        text = originals.setdefault(file, (ROOT / file).read_text())
        if text.count(before) != 1:
            return {"name": name, "outcome": "ERROR", "detail": f"pattern occurs {text.count(before)} times in {file}"}
    for file, before, after in edits:
        (ROOT / file).write_text((ROOT / file).read_text().replace(before, after))
    try:
        if scenario == "e2e" or scenario.startswith("e2e:"):
            # judged by an end-to-end server test (guest in server mode, host client through QEMU's user network):
            # `e2e` = the echo service, `e2e:<module>` = that test module (e.g. tests.test_server_shell)
            import subprocess
            module = "tests.test_server_echo" if scenario == "e2e" else scenario[4:]
            ran = subprocess.run([sys.executable, "-m", "unittest", module], cwd=ROOT, capture_output=True, text=True, timeout=900)
            detail = "; ".join(l for l in (ran.stdout + ran.stderr).splitlines() if l.startswith(("FAIL:", "ERROR:")))[:300]
            outcome = "SURVIVED" if ran.returncode == 0 else "rejected"
            return {"name": name, "scenario": scenario, "outcome": outcome, "detail": detail or "the end-to-end test accepted the mutant"}
        if scenario.startswith("host:"):
            detail = host_module_rejects(scenario[5:], tools)
            outcome = "SURVIVED" if detail is None else "rejected"
            return {"name": name, "scenario": scenario, "outcome": outcome, "detail": detail or "host unit tests accepted the mutant"}
        try:
            if hvf:
                from .arm64_hvf import HVF_OPTIONS
                image, symbols, _ = build("debug", scenario, tools, ("no-irq",))
                result = capture(vm_guard.command(qemu, [*HVF_OPTIONS, "-kernel", str(image)]))
                text = result["stdout"].decode(errors="replace") if isinstance(result["stdout"], bytes) else result["stdout"]
                if "FAIL" in text or "PANIC" in text:
                    raise ValueError("a self-test failed on real silicon: " + ",".join(l for l in text.splitlines() if "FAIL" in l)[:300])
                return {"name": name, "scenario": scenario, "outcome": "SURVIVED", "detail": "HVF accepted the mutant"}
            image, symbols, _ = build("debug", scenario, tools)
            result = capture(vm_guard.command(qemu, [*QEMU_OPTIONS, "-kernel", str(image)]))
            validate_transcript(result["stdout"], scenario, symbols)
        except (ValueError, CaptureError) as error:
            detail = str(error)
            if fragment is not None and fragment not in detail:
                return {"name": name, "scenario": scenario, "outcome": "REJECTED-FOR-ANOTHER-REASON", "detail": detail}
            return {"name": name, "scenario": scenario, "outcome": "rejected", "detail": detail}
        return {"name": name, "scenario": scenario, "outcome": "SURVIVED", "detail": "validation accepted the mutant"}
    finally:
        for file, text in originals.items():
            (ROOT / file).write_text(text)


def main():
    qemu = shutil.which("qemu-system-aarch64")
    if git_state()["dirty"]:
        print("working tree must be clean (sources are mutated and restored)", file=sys.stderr)
        return 2
    tools = rust_tools()
    hvf = "--hvf" in sys.argv
    names = [a for a in sys.argv[1:] if a != "--hvf"]
    pool = HVF_MUTATIONS if hvf else MUTATIONS
    shard = next((a for a in sys.argv[1:] if a.startswith("--shard=")), None)
    names = [a for a in names if not a.startswith("--shard=")]
    selected = [m for m in pool if not names or m[0] in names]
    if shard:  # --shard=i/n : mutation k is handled by shard k % n (the shards run in separate checkouts, in parallel)
        index, count = map(int, shard[8:].split("/"))
        selected = [m for k, m in enumerate(selected) if k % count == index]
    report = [run_one(*mutation[:6], tools, qemu, *mutation[6:], hvf=hvf) for mutation in selected]
    for entry in report:
        print(f"{entry['outcome']:>28}  {entry['name']}: {entry['detail']}")
    if not names and not hvf and not shard:  # only a complete run is a result worth recording
        (ROOT / "results/arm64-mutations.json").write_text(json.dumps({"git": git_state(), "mutations": report}, indent=2) + "\n")
    return 0 if all(entry["outcome"] == "rejected" for entry in report) else 1


if __name__ == "__main__":
    sys.exit(main())
