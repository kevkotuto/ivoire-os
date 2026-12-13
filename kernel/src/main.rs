#![no_std]
#![no_main]

#[cfg(all(feature = "ssh-admin", feature = "lab-shell-insecure"))]
compile_error!("ssh-admin and lab-shell-insecure are mutually exclusive");

#[path = "arch/aarch64/mod.rs"] mod arch;
#[path = "platform/qemu_virt/mod.rs"] mod platform;
#[path = "drivers/pl011.rs"] mod uart;
mod drivers { #[path = "../drivers/gicv2.rs"] pub mod gicv2; }
mod irq;
#[cfg(feature = "local-input")]
mod input;
#[cfg(feature = "local-input")]
mod input_console;
#[cfg(feature = "desktop")]
mod ramfb;
#[cfg(feature="desktop")]
mod virtio_gpu;
#[cfg(feature = "desktop-session")]
mod virtio_sound;
#[cfg(feature = "desktop")]
mod desktop_view;
#[cfg(feature = "desktop-session")]
mod desktop_auth;
#[cfg(feature = "desktop-session")]
mod desktop_capture;
#[cfg(feature = "desktop-session")]
mod desktop_network;
#[cfg(feature = "desktop-session")]
mod desktop_ipv6;
#[cfg(feature = "desktop-session")]
mod boot_mode;
#[cfg(feature = "desktop-session")]
mod desktop_tools;
#[cfg(feature="desktop-session")]
mod desktop_task_snapshot;
#[cfg(feature = "desktop-session")]
mod desktop_command;
#[cfg(feature = "desktop-session")]
mod desktop_clock;
#[cfg(feature = "desktop-session")]
mod desktop_files;
#[cfg(feature = "desktop-session")]
mod desktop_session;
extern crate alloc;
#[allow(unused_extern_crates)]
extern crate smoltcp;
mod dtb;
mod heap;
mod sched;
mod sched_core;
mod slots;
mod vmm;
mod process;
mod locale;
#[cfg(feature = "desktop-session")]
mod http_proxy;
mod el0_tests;
mod asid;
mod aspace;
mod elf;
mod ivlib;
mod caps;
mod usercopy;
mod procs;
mod openfiles;
mod smp;
mod spin;
mod klock;
mod pipes;
mod virtq;
mod virtio;
mod rng;
mod blk;
mod net;
mod net_tests;
mod netstack;
mod sockets;
#[cfg(feature = "server")]
mod server;
#[cfg(feature = "ssh-admin")]
mod ssh_admin;
#[cfg(feature = "ssh-admin")]
mod ssh_admin_config;
mod blk_tests;
mod tmpfs;
mod vfs;
mod programs;
mod sysabi;
mod uaccess;
mod loader;
mod loader_tests;
mod kalloc;
mod fdt;
mod memory;
mod pmm;
mod selftest;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};

// At most one test scenario feature may be enabled.
const SCENARIOS_ENABLED: usize = cfg!(feature="poison-bss") as usize + cfg!(feature="missing-bss-clear") as usize
    + cfg!(feature="test-panic") as usize + cfg!(feature="test-trap") as usize
    + cfg!(feature="test-fault-write-text") as usize + cfg!(feature="test-fault-write-rodata") as usize
    + cfg!(feature="test-fault-exec-data") as usize + cfg!(feature="test-fault-wxn-exec") as usize
    + cfg!(feature="test-fault-unmapped") as usize + cfg!(feature="test-fault-null") as usize
    + cfg!(feature="missing-mmu-enable") as usize + cfg!(feature="witness-rodata-rw") as usize
    + cfg!(feature="test-stack-overflow") as usize + cfg!(feature="test-double-fault") as usize
    + cfg!(feature="test-exception-stack-overflow") as usize + cfg!(feature="missing-irq-mask") as usize
    + cfg!(feature="missing-timer-enable") as usize + cfg!(feature="missing-gic-enable") as usize
    + cfg!(feature="test-fiq") as usize + cfg!(feature="missing-dtb-map") as usize
    + cfg!(feature="missing-pmm-poison") as usize + cfg!(feature="missing-double-free-check") as usize
    + cfg!(feature="test-fault-write-dtb") as usize + cfg!(feature="test-fault-past-dtb") as usize
    + cfg!(feature="test-fault-low-identity") as usize + cfg!(feature="missing-ttbr0-disable") as usize
    + cfg!(feature="missing-heap-poison") as usize + cfg!(feature="missing-heap-double-free-check") as usize
    + cfg!(feature="missing-vmm-guard") as usize + cfg!(feature="test-fault-stack-guard") as usize
    + cfg!(feature="test-fault-stack-top-guard") as usize + cfg!(feature="test-thread-stack-overflow") as usize
    + cfg!(feature="test-mutex-relock") as usize;
const _: () = assert!(SCENARIOS_ENABLED <= 1, "test features are mutually exclusive");
const HAS_ACTION: bool = cfg!(any(feature="test-panic", feature="test-trap",
    feature="test-fault-write-text", feature="test-fault-write-rodata", feature="test-fault-exec-data",
    feature="test-fault-wxn-exec", feature="test-fault-unmapped", feature="test-fault-null",
    feature="witness-rodata-rw", feature="test-stack-overflow", feature="test-double-fault",
    feature="test-exception-stack-overflow", feature="test-fiq", feature="test-fault-write-dtb",
    feature="test-fault-past-dtb", feature="test-fault-low-identity", feature="test-fault-stack-guard",
    feature="test-fault-stack-top-guard", feature="test-thread-stack-overflow", feature="test-mutex-relock"));

#[used] #[unsafe(no_mangle)] #[unsafe(link_section=".bss.boot_probes")]
static mut bss_probe_a: u64 = 0;
#[used] #[unsafe(no_mangle)] #[unsafe(link_section=".bss.boot_probes")]
static mut bss_probe_b: u64 = 0;
// Written by boot.S with the MMU off (BSS, so after the clear): the SCTLR_EL1 value at entry.
#[used] #[unsafe(no_mangle)] #[unsafe(link_section=".bss.boot_probes")]
static mut boot_sctlr: u64 = 0;
#[used] #[unsafe(no_mangle)] #[unsafe(link_section=".data.boot_probes")]
static mut data_probe_a: u64 = 0x1122334455667788;
#[used] #[unsafe(no_mangle)] #[unsafe(link_section=".data.boot_probes")]
static mut data_probe_b: u64 = 0x8877665544332211;

const FATAL_READY: u64 = 0x51afe001;
const FATAL_ACTIVE: u64 = 0x51afe002;
const CONSOLE_COLD: u64 = 0xc0110001;
const CONSOLE_READY: u64 = 0xc0110002;
#[used] #[unsafe(no_mangle)] #[unsafe(link_section=".data.fatal")]
static mut fatal_state: u64 = FATAL_READY;
#[used] #[unsafe(no_mangle)] #[unsafe(link_section=".data.fatal")]
static mut console_state: u64 = CONSOLE_COLD;
// Guard against re-entering the nested-fault path (a fault on the emergency stack would loop forever).
#[used] #[unsafe(no_mangle)] #[unsafe(link_section=".data.fatal")]
static mut double_state: u64 = FATAL_READY;

// One page, page aligned, holding a `ret`: the WXN probe (mapped RW without PXN by that scenario only).
#[cfg(feature="test-fault-wxn-exec")]
#[repr(C, align(4096))]
struct ProbePage([u32; 1024]);
#[cfg(feature="test-fault-wxn-exec")]
#[used] #[unsafe(no_mangle)] #[unsafe(link_section=".data.wxn_probe")]
static mut wxn_probe: ProbePage = {
    let mut words = [0u32; 1024];
    words[0] = 0xd65f03c0; // ret
    ProbePage(words)
};

// Write target for the read-only-data scenarios.
#[cfg(any(feature="test-fault-write-rodata", feature="witness-rodata-rw"))]
#[used] #[unsafe(no_mangle)]
static test_rodata_target: u64 = 0x0123_4567_89ab_cdef;

unsafe extern "C" {
    static __stack_bottom: u8;
    static __stack_top: u8;
    static __pgtbl_start: u8;
    #[cfg(any(feature="test-trap", feature="test-double-fault", feature="test-exception-stack-overflow"))]
    fn trigger_test_brk() -> !;
    #[cfg(any(feature="test-stack-overflow", feature="test-exception-stack-overflow", feature="test-thread-stack-overflow"))]
    fn overflow_recurse() -> !;
    #[cfg(any(feature="test-fault-write-text", feature="test-fault-write-rodata", feature="witness-rodata-rw",
              feature="test-fault-write-dtb", feature="test-fault-stack-guard", feature="test-fault-stack-top-guard"))]
    fn fault_store(address: usize);
    #[cfg(any(feature="test-fault-unmapped", feature="test-fault-null", feature="test-double-fault",
              feature="test-fault-past-dtb", feature="test-fault-low-identity"))]
    fn fault_load(address: usize) -> u8;
    #[cfg(any(feature="test-fault-exec-data", feature="test-fault-wxn-exec"))]
    fn fault_call(address: usize);
    #[cfg(feature="test-fault-write-text")] fn test_text_target();
}

fn ensure_console() {
    // Safety: initialized .data, single CPU, no interrupts; valid before BSS clear.
    if unsafe { read_volatile(addr_of!(console_state)) } != CONSOLE_READY {
        uart::initialize();
        unsafe { write_volatile(addr_of_mut!(console_state), CONSOLE_READY) };
    }
}
fn enter_fatal() {
    // Safety: the .data guard remains valid in every injected BSS scenario; the cast views the same word as an atomic.
    let won = unsafe { (*(addr_of!(fatal_state) as *const core::sync::atomic::AtomicU64)).compare_exchange(FATAL_READY, FATAL_ACTIVE, core::sync::atomic::Ordering::AcqRel, core::sync::atomic::Ordering::Acquire).is_ok() };
    // Several cores may die together: exactly one reports, the others stop silently.
    if !won { arch::halt(); }
    ensure_console();
    uart::seize(); // nobody else will print: take the console even if a core that is gone held it
}
pub(crate) fn fatal_panic(reason: &str) -> ! {
    enter_fatal();
    uart::text("DIAG panic_reason="); uart::text(reason); uart::text("\nPANIC\n");
    arch::halt()
}

#[unsafe(no_mangle)]
extern "C" fn rust_kernel_main() -> ! {
    klock::note_boot_core();
    ensure_console();
    uart::text("BOOT_START\n");
    let mut registers = arch::registers();
    // SCTLR as it was when the firmware handed over (the live register now has the MMU bits set by boot.S).
    // Safety: aligned object written once by boot.S before any Rust code ran.
    registers[3] = unsafe { read_volatile(addr_of!(boot_sctlr)) };
    for (key, value) in ["current_el", "spsel", "sp", "sctlr"].iter().zip(registers) {
        uart::number(key, value);
    }
    // Safety: linker-kept aligned objects, no aliases or concurrent accesses.
    let probes = unsafe { [
        read_volatile(addr_of!(bss_probe_a)), read_volatile(addr_of!(bss_probe_b)),
        read_volatile(addr_of!(data_probe_a)), read_volatile(addr_of!(data_probe_b)),
    ] };
    for (key, value) in ["bss_probe_a", "bss_probe_b", "data_probe_a", "data_probe_b"].iter().zip(probes) {
        uart::number(key, value);
    }
    let configuration = uart::configuration();
    for (key, value) in ["uart_ibrd", "uart_fbrd", "uart_lcrh", "uart_cr", "uart_imsc", "uart_dmacr"].iter().zip(configuration) {
        uart::number(key, value as u64);
    }
    let bottom = addr_of!(__stack_bottom) as usize as u64;
    let top = addr_of!(__stack_top) as usize as u64;
    let mut failure = if registers[0] != 4 || registers[1] != 0 { "el_failed" }
        else if registers[2] < bottom || registers[2] > top || registers[2] % 16 != 0 { "sp_failed" }
        else if registers[3] & 0x0208_1005 != 0 { "sctlr_failed" }
        else if probes[0] != 0 || probes[1] != 0 { "bss_failed" }
        else if probes[2..] != [0x1122334455667788, 0x8877665544332211] { "data_failed" }
        else if configuration != uart::CONFIG.map(|(_, value)| value) { "uart_failed" }
        else { "ok" };
    // The page tables live in BSS: only build them once every entry contract has been verified.
    let mut reason = "boot_check_failed";
    if failure == "ok" {
        // The DTB header is read through the transitional direct map; the pages it covers are then mapped read-only.
        let dtb_size = dtb::read_header().unwrap_or(0);
        let activated = arch::mmu::bring_up(dtb_size);
        if let Err(message) = activated { reason = message; }
        let post = arch::mmu::observe();
        let running_high = arch::mmu::running_high();
        for (key, value) in ["mmfr0", "sctlr_post", "tcr_post", "ttbr0_post", "ttbr1_post", "vbar_post"].iter().zip(post) {
            uart::number(key, value);
        }
        uart::number("pc_high", running_high as u64);
        let (ttbr1, ttbr0, vbar) = arch::mmu::expected_registers();
        let expected_tcr = arch::pagetable::tcr(post[0] & 0xf).unwrap_or(0);
        if activated.is_err()
            || post[1] & arch::mmu::SCTLR_ENABLE != arch::mmu::SCTLR_ENABLE
            || post[2] != expected_tcr
            || post[3] != ttbr0
            || post[4] != ttbr1
            || post[5] != vbar
            || !running_high
        { failure = "mmu_failed"; }
        if failure == "ok" {
            failure = after_mmu();
        }
    }
    uart::text("DIAG check_result="); uart::text(failure); uart::text("\n");
    if failure != "ok" { fatal_panic(reason); }
    uart::text("BOOT_CHECKS_OK\n");
    if HAS_ACTION { scenario_action(); }
    uart::text("BOOT_OK\n");
    #[cfg(feature = "server")]
    server::run();
    #[allow(unreachable_code)]
    arch::halt()
}

/// Everything that runs once the MMU is on. Kept out of line so that the code executed with the MMU off
/// (entry checks, page-table build, DTB header read) stays free of library `memset`/`memcpy` calls: the ELF
/// inspector verifies which functions call them.
#[inline(never)]
fn after_mmu() -> &'static str {
    let mut failure = "ok";
    {
        if failure == "ok" && !cfg!(feature = "no-irq") {
            let report = irq::run_phase();
            uart::number("cntfrq", report.cntfrq);
            for (key, value) in ["gicd_ctlr", "gicc_ctlr", "gic_icfgr1"].iter().zip(report.gic) {
                uart::number(key, value as u64);
            }
            uart::number("irq_masked_seen", report.masked_seen as u64);
            uart::number("irq_late_delivery", report.late_delivery as u64);
            uart::number("irq_ticks", report.ticks as u64);
            uart::number("irq_early", report.early as u64);
            uart::number("daif_in_handler", report.daif);
            uart::number("irq_frame_mismatch", report.frame_mismatch);
            failure = report.failure;
        }
        if failure == "ok" {
            uart::number("dtb_size", dtb::size() as u64);
            match memory::init() {
                Ok(summary) => {
                    kalloc::HEAP.configure();
                    if vmm::init().is_err() { fatal_panic("vmm_init_failed"); }
                    let smp_report = smp::bring_up();
                    if let Ok(report) = &smp_report { smp::record_summary(report); }
                    if sched::init().is_err() { fatal_panic("sched_init_failed"); }
                    SCHED_ON.store(true, core::sync::atomic::Ordering::Relaxed);
                    uart::number("pmm_ram_base", summary.base);
                    uart::number("pmm_ram_end", summary.end);
                    uart::number("pmm_total_frames", summary.total);
                    uart::number("pmm_reserved_frames", summary.reserved);
                    uart::number("pmm_free_frames", summary.free);
                    uart::number("pmm_truncated_frames", summary.truncated);
                    #[cfg(feature = "desktop")]
                    uart::number("pmm_verified_frame", summary.verified_frame);
                    match smp_report {
                        Ok(report) => {
                            uart::number("smp_cpus_expected", report.expected as u64);
                            uart::number("smp_cpus_online", report.online as u64);
                            uart::number("smp_cpus_failed", report.failed as u64);
                        }
                        Err(_) => {
                            uart::number("smp_cpus_expected", 0);
                            uart::number("smp_cpus_online", 0);
                            uart::number("smp_cpus_failed", 0);
                        }
                    }
                    if !cfg!(feature = "server") && selftest::run_all() != 0 { failure = "selftest_failed"; }
                }
                Err(_) => failure = "dtb_failed",
            }
        }
    }
    failure
}

/// The accesses below must fault; reaching `no_fault` means a protection did not work.
#[allow(dead_code)]
fn no_fault() -> ! {
    uart::text("DIAG fault_result=no_fault\nNO_FAULT\n");
    arch::halt()
}

fn scenario_action() {
    #[cfg(feature="test-panic")] panic!("deliberate");
    #[cfg(any(feature="test-trap", feature="test-double-fault", feature="test-exception-stack-overflow"))]
    unsafe { trigger_test_brk(); }
    #[cfg(feature="test-stack-overflow")] unsafe { overflow_recurse(); }
    #[cfg(feature="test-fiq")] {
        drivers::gicv2::route_to_fiq();
        arch::timer::start(arch::timer::frequency() / 200);
        arch::fiq_unmask();
        let end = arch::timer::counter() + arch::timer::frequency();
        while arch::timer::counter() < end { core::hint::spin_loop(); }
        no_fault()
    }
    // Safety (all faults below): deliberate accesses through named assembly sites.
    #[cfg(feature="test-fault-write-text")] unsafe { fault_store(test_text_target as unsafe extern "C" fn() as usize); no_fault() }
    #[cfg(any(feature="test-fault-write-rodata", feature="witness-rodata-rw"))]
    unsafe { fault_store(addr_of!(test_rodata_target) as usize); no_fault() }
    #[cfg(feature="test-fault-exec-data")] unsafe { fault_call(addr_of!(data_probe_a) as usize); no_fault() }
    #[cfg(feature="test-fault-wxn-exec")] unsafe { fault_call(addr_of!(wxn_probe) as usize); no_fault() }
    // The hole is in the TTBR1 tables, so it is addressed through the direct map (the low half faults at level 0).
    #[cfg(feature="test-fault-unmapped")] unsafe { fault_load(platform::mmio(0x8000_0000)); no_fault() }
    // The identity alias of a kernel page: gone with TTBR0 (translation fault, level 0).
    #[cfg(feature="test-fault-low-identity")] unsafe { fault_load(0x4008_1000); no_fault() }
    // The first stack slot after the self-tests released theirs: its lower guard ends at `low`, its upper begins at `top`.
    // A thread overflows its own stack: the guard faults on the exception stack, the diagnostic names the guard.
    #[cfg(feature="test-thread-stack-overflow")]
    {
        extern "C" fn overflow(_: usize) { unsafe { overflow_recurse() } }
        let tid = sched::spawn(overflow, 0).unwrap_or_else(|_| fatal_panic("no_thread"));
        let _ = sched::join(tid);
        no_fault()
    }
    // Locking a mutex the thread already holds is a bug that would silently unbalance the next unlock: it is fatal.
    #[cfg(feature="test-mutex-relock")]
    {
        static LOCK: sched::KMutex = sched::KMutex::new();
        LOCK.lock();
        LOCK.lock();
        no_fault()
    }
    #[cfg(feature="test-fault-stack-guard")]
    unsafe { let stack = vmm::alloc_stack().unwrap_or_else(|| fatal_panic("no_stack")); fault_store((stack.low - 8) as usize); no_fault() }
    #[cfg(feature="test-fault-stack-top-guard")]
    unsafe { let stack = vmm::alloc_stack().unwrap_or_else(|| fatal_panic("no_stack")); fault_store(stack.top as usize); no_fault() }
    #[cfg(feature="test-fault-null")] unsafe { fault_load(0); no_fault() }
    // DTB pages are read-only; the first page after the 35570-byte blob (nine pages) is not mapped.
    #[cfg(feature="test-fault-write-dtb")] unsafe { fault_store(platform::mmio(0x4000_0000)); no_fault() }
    #[cfg(feature="test-fault-past-dtb")] unsafe { fault_load(platform::mmio(0x4000_9000)); no_fault() }
}

/// Synchronous exception taken from the kernel (vector 0): the frame is on the exception stack.
#[unsafe(no_mangle)]
extern "C" fn rust_sync(frame: *mut arch::Frame) {
    let (esr, far): (u64, u64);
    // Safety: system register reads at EL1; `frame` was saved by the vector on the exception stack.
    let elr = unsafe {
        core::arch::asm!("mrs {0}, ESR_EL1", "mrs {1}, FAR_EL1", out(reg) esr, out(reg) far,
                         options(nomem, nostack, preserves_flags));
        (*frame).elr
    };
    // `svc` from a kernel thread (EC 0x15): the scheduler may exchange the saved frame; the vector then returns.
    if esr >> 26 == 0x15 && sched_enabled() {
        // Safety: `frame` is the exclusive frame the vector just saved on the exception stack.
        sched::on_svc(unsafe { &mut *frame }, (esr & 0xffff) as u16);
        process::before_eret(unsafe { &mut *frame });
        return;
    }
    rust_exception(0, esr, elr, far)
}

/// Vector 8: synchronous exception from EL0 (system call or user fault).
#[unsafe(no_mangle)]
extern "C" fn rust_sync_el0(frame: *mut arch::Frame) {
    let (esr, far): (u64, u64);
    // Safety: system register reads at EL1; `frame` was saved by the vector on the exception stack.
    unsafe { core::arch::asm!("mrs {0}, ESR_EL1", "mrs {1}, FAR_EL1", out(reg) esr, out(reg) far, options(nomem, nostack, preserves_flags)) };
    process::on_sync_el0(unsafe { &mut *frame }, esr, far);
}

/// Vector 9: IRQ taken from EL0.
#[unsafe(no_mangle)]
extern "C" fn rust_irq_el0(frame: *mut arch::Frame) {
    // Safety: the exclusive frame the vector just saved.
    process::on_irq_el0(unsafe { &mut *frame });
}

/// Vectors 10/11: FIQ or SError from EL0.
#[unsafe(no_mangle)]
extern "C" fn rust_async_el0(frame: *mut arch::Frame, vector: u64) {
    // Safety: the exclusive frame the vector just saved.
    let esr: u64;
    // Safety: system register read at EL1.
    unsafe { core::arch::asm!("mrs {0}, ESR_EL1", out(reg) esr, options(nomem, nostack, preserves_flags)) };
    process::on_async_el0(unsafe { &mut *frame }, vector, esr);
}

fn sched_enabled() -> bool {
    SCHED_ON.load(core::sync::atomic::Ordering::Relaxed)
}
static SCHED_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[unsafe(no_mangle)]
extern "C" fn rust_exception(vector: u64, esr: u64, elr: u64, far: u64) -> ! {
    // A fault on a secondary core is a recorded test result for the boot core, not the end of the system (smp.rs).
    smp::secondary_fault(vector, esr, elr, far);
    enter_fatal();
    uart::number("vector", vector); uart::number("esr", esr); uart::number("elr", elr); uart::number("far", far);
    uart::number("sp", arch::sp());
    // Nested-fault scenarios: fault again from inside this handler (stack SP_EL1).
    // Safety: deliberate faults through named assembly sites.
    #[cfg(feature="test-double-fault")] unsafe { fault_load(0); }
    #[cfg(feature="test-exception-stack-overflow")] unsafe { overflow_recurse(); }
    uart::text("EXCEPTION\n"); arch::halt()
}

/// Fault taken while already on SP_EL1 (vectors 4..7): runs on the emergency stack, once.
#[unsafe(no_mangle)]
extern "C" fn rust_double_fault(vector: u64, esr: u64, elr: u64, far: u64) -> ! {
    smp::secondary_fault(vector, esr, elr, far);
    // Safety: the .data guard is valid in every scenario; the cast views the same word as an atomic.
    let won = unsafe { (*(addr_of!(double_state) as *const core::sync::atomic::AtomicU64)).compare_exchange(FATAL_READY, FATAL_ACTIVE, core::sync::atomic::Ordering::AcqRel, core::sync::atomic::Ordering::Acquire).is_ok() };
    if !won { arch::halt(); }
    ensure_console();
    uart::seize();
    uart::number("vector", vector); uart::number("esr", esr); uart::number("elr", elr); uart::number("far", far);
    uart::number("sp", arch::sp());
    uart::text("DOUBLE_FAULT\n"); arch::halt()
}

/// IRQ taken from the kernel (vector 1): saved frame on the exception stack, returns with `eret`.
#[unsafe(no_mangle)]
extern "C" fn rust_irq(frame: *mut arch::Frame) {
    // A secondary core only takes software interrupts (and says so); it never runs the scheduler.
    if smp::secondary_irq() { return; }
    if uart::held_by_me() { fatal_panic("irq_inside_console"); }
    // Safety: `frame` is the exclusive frame the vector just saved on the exception stack.
    if irq::on_irq(unsafe { &mut *frame }).is_err() { fatal_panic("unexpected_irq"); }
    process::before_eret(unsafe { &mut *frame });
}
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    fatal_panic(if cfg!(feature="test-panic") && info.message().as_str() == Some("deliberate") { "deliberate" } else { "unexpected_panic" })
}
