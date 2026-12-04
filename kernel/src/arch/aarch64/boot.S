// Early boot, executed at the physical address QEMU jumps to, with the MMU off. This is the only code linked
// at a low address; every other symbol is a high virtual address, so addresses are taken from the literal pool
// (`ldr x, =sym`, ABS64) and converted with `pa = va - KERNEL_BASE` (x19). No `adrp` towards high symbols (±4 GiB).
.section .text.boot,"ax"
.global _start
.type _start,%function
_start:
    msr daifset, #15
    msr tpidr_el1, xzr                 // per-core data pointer: UNKNOWN at reset, 0 = not installed yet (smp.rs)
    mrs x0, CurrentEL
    cmp x0, #4
    b.ne boot_halt
    mrs x1, sctlr_el1
    mov x2, #0x1005
    movk x2, #0x208, lsl #16          // M, C, I, WXN, EE must all be clear on entry
    tst x1, x2
    b.ne boot_halt
    mov x21, x1                        // entry SCTLR: published once the BSS is cleared
    mrs x2, id_aa64mmfr0_el1
    ubfx x2, x2, #28, #4
    cmp x2, #0xf                       // TGran4 == 0b1111: 4 KiB translation granule unsupported
    b.eq boot_halt
    ldr x19, =__kernel_base

    // Clean+invalidate the BSS lines BEFORE writing to it: a stale dirty line left by firmware must reach memory now
    // (it cannot overwrite our zeroes later), and no stale line may shadow the BSS or the tables once caches are on.
    // Bounds are aligned outwards to whole lines; edge lines may share bytes with .data, which `civac` preserves.
    mrs x2, ctr_el0
    ubfx x2, x2, #16, #4
    mov x3, #4
    lsl x3, x3, x2                     // data cache line size in bytes
    sub x6, x3, #1
    ldr x4, =__bss_start
    sub x4, x4, x19
    bic x4, x4, x6                     // round the start down to a line
    ldr x5, =__bss_end
    sub x5, x5, x19
    add x5, x5, x6
    bic x5, x5, x6                     // round the end up to a line
5:  dc civac, x4
    add x4, x4, x3
    cmp x4, x5
    b.lo 5b
    dsb sy
.if {poison}
    ldr x0, =__bss_start
    sub x0, x0, x19
    ldr x1, =__bss_end
    sub x1, x1, x19
    mov w2, #0xa5
1:  cmp x0, x1
    b.hs 2f
    strb w2, [x0], #1
    b 1b
2:
.endif
.if !{skip_clear}
    ldr x0, =__bss_start
    sub x0, x0, x19
    ldr x1, =__bss_end
    sub x1, x1, x19
3:  cmp x0, x1
    b.hs 4f
    str xzr, [x0], #8
    b 3b
4:
.endif
    ldr x0, =boot_sctlr
    sub x0, x0, x19
    str x21, [x0]

    // Early tables (1 GiB blocks, transitional and unprotected): TTBR0 identity keeps the physical PC valid across
    // the MMU enable; TTBR1 maps devices (index 0) and RAM (index 1) at KERNEL_BASE + PA.
    ldr x0, =boot_l1_low
    sub x0, x0, x19                    // x0 = physical address of the TTBR0 table
    ldr x1, =boot_l1_high
    sub x1, x1, x19                    // x1 = physical address of the TTBR1 table
    movz x2, #0x0705                   // block | AttrIdx 1 (Normal) | SH inner | AF, EL1 RW, executable
    mov x3, #0x40000000
    orr x2, x2, x3                     // RAM block at 0x40000000
    str x2, [x0, #8]                   // TTBR0[1]: identity
    mov x4, #1
    lsl x4, x4, #54
    orr x2, x2, x4                     // UXN: never executable from EL0
    str x2, [x1, #8]                   // TTBR1[1]: KERNEL_BASE + 0x40000000
    movz x5, #0x0401                   // block | AttrIdx 0 (Device-nGnRnE) | AF
    mov x6, #3
    lsl x6, x6, #53
    orr x5, x5, x6                     // PXN | UXN
    str x5, [x1, #0]                   // TTBR1[0]: devices below 1 GiB

    mov x2, #0xff00
    msr mair_el1, x2                   // Attr0 Device-nGnRnE, Attr1 Normal write-back
    mrs x2, id_aa64mmfr0_el1
    and x2, x2, #0xf
    mov x3, #5
    cmp x2, x3
    csel x2, x2, x3, ls                // IPS = min(PARange, 5)
    ldr x3, =EARLY_TCR
    orr x3, x3, x2, lsl #32
    msr tcr_el1, x3
    msr ttbr0_el1, x0
    msr ttbr1_el1, x1
    isb
    tlbi vmalle1
    dsb nsh
    isb
    ic iallu
    dsb nsh
    isb
    mrs x2, sctlr_el1
    bic x2, x2, #2                     // A = 0: no alignment-fault checking of data accesses (reset value is UNKNOWN)
    mov x3, #0x1005                    // M | C | I; WXN comes later, once the final tables replace these RWX blocks
    orr x2, x2, x3
    msr sctlr_el1, x2
    msr cpacr_el1, xzr                 // FPEN = 0: every FP/SIMD instruction traps (the kernel is softfloat; lot 7 saves FP state)
    isb

    // The high half is live. Stacks: exception stack on SP_EL1, the kernel itself on SP_EL0.
    msr spsel, #1
    ldr x0, =__exc_top
    mov sp, x0
    msr spsel, #0
    ldr x0, =__stack_top
    mov sp, x0
    ldr x0, =__vectors
    msr vbar_el1, x0
    isb
    ldr x0, =rust_kernel_main
    br x0

.global boot_halt
boot_halt:
    wfi
    b boot_halt

// Replace TTBR1 from the physical (identity-mapped) page, so that the switch does not run on the table being replaced.
// x0 = physical address of the new L1 table. Called through TTBR0 before it is disabled.
.global ttbr1_switch
.type ttbr1_switch,%function
ttbr1_switch:
    mrs x9, daif
    msr daifset, #15
    dsb ish
    msr ttbr1_el1, x0
    isb
    tlbi vmalle1
    dsb ish
    isb
    msr daif, x9
    ret
.size ttbr1_switch, .-ttbr1_switch

.equ EARLY_TCR, (25) | (1 << 8) | (1 << 10) | (3 << 12) | (25 << 16) | (1 << 24) | (1 << 26) | (3 << 28) | (2 << 30)
.ltorg

// Early boot tables: three 4 KiB pages in BSS (zeroed above). The third is the permanent empty TTBR0 target.
.section .bss.boot_pgtbl,"aw",%nobits
.balign 4096
.global boot_l1_low
boot_l1_low:
    .space 4096
.global boot_l1_high
boot_l1_high:
    .space 4096
.global empty_ttbr0
empty_ttbr0:
    .space 4096

.section .text.boot,"ax"
// ---------------------------------------------------------------------------------------------------------------------
// Secondary processors (lot 16a). PSCI CPU_ON starts a core here with the MMU and caches off, at EL1, with the physical
// address of its boot record (`smp::BootRecord`, cleaned to the point of coherency by the boot processor) in x0.
// Record layout (bytes): 0 ttbr0 (the identity table), 8 ttbr1, 16 mair, 24 tcr, 32 sctlr, 40 ttbr0 (final), 48 vbar,
// 56 sp_el1, 64 sp_el0, 72 index. The core takes the page tables the boot processor built, as they are live now.
.global secondary_entry
.type secondary_entry,%function
secondary_entry:
    msr daifset, #15
    msr tpidr_el1, xzr                 // installed by `secondary_main`; 0 until then
    mov x20, x0                        // x20 = physical address of the boot record
    mov x1, #1
    str x1, [x20, #80]                 // stage 1: entered (written with the MMU off: the boot core cleans the line before it reads)
    mrs x1, CurrentEL
    cmp x1, #4
    b.ne 9f                            // not at EL1
    mrs x1, sctlr_el1
    mov x2, #0x1005
    tst x1, x2
    b.ne 9f                            // MMU or caches already on: not the state PSCI promises
    ldr x1, [x20, #16]
    msr mair_el1, x1
    ldr x1, [x20, #24]
    msr tcr_el1, x1
    ldr x1, [x20, #0]
    msr ttbr0_el1, x1                  // identity map: keeps the physical PC valid across the MMU enable
    ldr x1, [x20, #8]
    msr ttbr1_el1, x1
    isb
    tlbi vmalle1
    dsb nsh
    isb
    ic iallu
    dsb nsh
    isb
    mrs x2, sctlr_el1
    bic x2, x2, #2                     // A = 0, as for the boot processor
    mov x3, #0x1005                    // M | C | I; WXN only after the jump, the identity blocks are writable
    orr x2, x2, x3
    msr sctlr_el1, x2
    msr cpacr_el1, xzr                 // FP/SIMD trap, as for the boot processor
    isb
    ldr x0, =secondary_high
    br x0
9:  mov x1, #0xe1
    str x1, [x20, #80]                 // stage 0xe1: unexpected entry state
10: wfe
    b 10b
.ltorg
.size secondary_entry, .-secondary_entry

.text
.global secondary_high
.type secondary_high,%function
secondary_high:
    // The high half is live. x20 is the physical address of the record: reach it through the direct map.
    ldr x19, =__kernel_base
    add x21, x20, x19
    mov x1, #2
    str x1, [x21, #80]                 // stage 2: the MMU is on, running in the high half
    ldr x1, [x21, #32]
    msr sctlr_el1, x1                  // the final value of the boot processor: WXN set, the identity blocks stop being executable
    isb
    ldr x1, [x21, #40]
    msr ttbr0_el1, x1                  // the empty table: a kernel access to a low address faults
    isb
    tlbi vmalle1
    dsb nsh
    isb
    ldr x1, [x21, #48]
    msr vbar_el1, x1
    isb
    msr spsel, #1
    ldr x0, [x21, #56]
    mov sp, x0                         // SP_EL1: this core's exception stack
    msr spsel, #0
    ldr x0, [x21, #64]
    mov sp, x0                         // SP_EL0: this core's kernel stack
    mov x1, #3
    str x1, [x21, #80]                 // stage 3: vectors and stacks set
    ldr x0, [x21, #72]                 // the core's index
    bl secondary_main
1:  wfe
    b 1b
.size secondary_high, .-secondary_high

// The physical address of `secondary_entry` for PSCI (an absolute 64-bit relocation: a high-linked Rust function cannot reach
// the low-linked symbol with an `adrp`, and its virtual address would be a jump into nothing with the MMU off).
.section .rodata.secondary,"a"
.balign 8
.global secondary_entry_pa
secondary_entry_pa:
    .quad secondary_entry

// Back to the idle loop of a secondary core after a fault was recorded: both stacks start again from their tops (the
// exception stack was entered once more by the fault). x0 = the core's PerCpu (offsets: 0 index, 16 SP_EL1 top, 24 SP_EL0 top).
.text
.global secondary_restart
.type secondary_restart,%function
secondary_restart:
    msr daifset, #15
    ldr x1, [x0, #16]
    msr spsel, #1
    mov sp, x1
    msr spsel, #0
    ldr x1, [x0, #24]
    mov sp, x1
    ldr x0, [x0, #0]
    bl secondary_idle
1:  wfe
    b 1b
.size secondary_restart, .-secondary_restart
