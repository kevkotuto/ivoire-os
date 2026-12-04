// Exception vectors. The kernel runs on SP_EL0, so exceptions it takes arrive at vectors 0..3 on SP_EL1.
// Vectors 4..7 mean "taken while already on SP_EL1", i.e. inside a handler: a nested fault.
.section .text.vectors,"ax"
.balign 2048
.global __vectors
__vectors:
.macro VECTOR target
    b \target
    .balign 128
.endm
    VECTOR sync_sp0_entry        // 0  Current EL, SP0, synchronous
    VECTOR irq_sp0_entry         // 1  IRQ
    VECTOR fatal_stub_2          // 2  FIQ
    VECTOR fatal_stub_3          // 3  SError
    VECTOR double_fault_4        // 4  Current EL, SPx, synchronous
    VECTOR double_fault_5        // 5  IRQ
    VECTOR double_fault_6        // 6  FIQ
    VECTOR double_fault_7        // 7  SError
    VECTOR sync_el0_entry        // 8  Lower EL, AArch64, synchronous (svc, user faults)
    VECTOR irq_el0_entry         // 9  IRQ taken from EL0
    VECTOR fiq_el0_entry         // 10 FIQ from EL0: the process is killed, never the kernel
    VECTOR serror_el0_entry      // 11 SError from EL0: same
    VECTOR fatal_stub_12         // 12..15 lower EL, AArch32
    VECTOR fatal_stub_13
    VECTOR fatal_stub_14
    VECTOR fatal_stub_15
.global __vectors_end
__vectors_end:

// Full exception frame: x0..x29 at 0..239, x30 at 240, SP_EL0 at 248, ELR at 256, SPSR at 264 (272 bytes).
.macro SAVE_FRAME
    sub sp, sp, #272
    stp x0, x1, [sp, #0]
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x8, x9, [sp, #64]
    stp x10, x11, [sp, #80]
    stp x12, x13, [sp, #96]
    stp x14, x15, [sp, #112]
    stp x16, x17, [sp, #128]
    stp x18, x19, [sp, #144]
    stp x20, x21, [sp, #160]
    stp x22, x23, [sp, #176]
    stp x24, x25, [sp, #192]
    stp x26, x27, [sp, #208]
    stp x28, x29, [sp, #224]
    str x30, [sp, #240]
    mrs x0, sp_el0
    mrs x1, elr_el1
    mrs x2, spsr_el1
    str x0, [sp, #248]
    stp x1, x2, [sp, #256]
.endm
.macro RESTORE_FRAME
    ldp x1, x2, [sp, #256]
    msr elr_el1, x1
    msr spsr_el1, x2
    ldr x0, [sp, #248]
    msr sp_el0, x0
    ldp x0, x1, [sp, #0]
    ldp x2, x3, [sp, #16]
    ldp x4, x5, [sp, #32]
    ldp x6, x7, [sp, #48]
    ldp x8, x9, [sp, #64]
    ldp x10, x11, [sp, #80]
    ldp x12, x13, [sp, #96]
    ldp x14, x15, [sp, #112]
    ldp x16, x17, [sp, #128]
    ldp x18, x19, [sp, #144]
    ldp x20, x21, [sp, #160]
    ldp x22, x23, [sp, #176]
    ldp x24, x25, [sp, #192]
    ldp x26, x27, [sp, #208]
    ldp x28, x29, [sp, #224]
    ldr x30, [sp, #240]
    add sp, sp, #272
.endm

// Every vector that returns goes through this one sequence, so none can skip the kernel lock (klock.rs): the lock is taken
// once the frame is saved and one level is given back (with the depth check) before it is restored. `kernel_enter` and
// `kernel_exit` are ordinary calls: everything they may clobber is already in the frame, and the handler's own arguments
// are set up after `kernel_enter`.
.macro ENTRY handler, vector=-1
    SAVE_FRAME
    bl kernel_enter
    mov x0, sp
.if \vector >= 0
    mov x1, #\vector
.endif
    bl \handler
    mov x0, sp
    bl kernel_exit
    RESTORE_FRAME
    eret
.endm

sync_sp0_entry:
    ENTRY rust_sync

irq_sp0_entry:
    ENTRY rust_irq

// From EL0 (vectors 8..11): the same frame, but the Rust side first parks TTBR0 on the empty page (pseudo-PAN).
sync_el0_entry:
    ENTRY rust_sync_el0

irq_el0_entry:
    ENTRY rust_irq_el0

fiq_el0_entry:
    ENTRY rust_async_el0, 10

serror_el0_entry:
    ENTRY rust_async_el0, 11

// Fatal stubs identify their vector and never resume; overwriting x0-x3 needs no saved frame.
.irp id,2,3,12,13,14,15
fatal_stub_\id:
    mov x0, #\id
    b fatal_vector
.endr
fatal_vector:
    mrs x1, esr_el1
    mrs x2, elr_el1
    mrs x3, far_el1
    b rust_exception

// Nested faults: push nothing on SP_EL1 (it may sit at the edge of its guard page) and switch to the
// emergency stack. ESR/ELR/FAR printed are those of the nested fault; registers are lost (fatal path).
.irp id,4,5,6,7
double_fault_\id:
    // The emergency stack of THIS core: PerCpu.emerg_top through TPIDR_EL1 (smp.rs); the static one before it is installed.
    mrs x9, tpidr_el1
    cbz x9, 1f
    ldr x9, [x9, #8]
    cbnz x9, 2f
1:  ldr x9, =__emerg_top
2:  mov sp, x9
    mov x0, #\id
    mrs x1, esr_el1
    mrs x2, elr_el1
    mrs x3, far_el1
    b rust_double_fault
.endr
.ltorg
