.section .text.boot,"ax"
.global _start
.type _start,%function
_start:
    // AArch64 Image header. Firmware and QEMU can load the same flat binary.
    b pi4_entry
    .long 0
    .quad 0x80000                       // text_offset from physical RAM base
    .quad __raspi4_image_size           // includes the BSS and stack
    .quad 0                            // little-endian, load near the beginning of RAM
    .quad 0, 0, 0
    .long 0x644d5241                    // AArch64 Image magic, "ARM\x64"
    .long 0

pi4_entry:
    msr daifset, #15
    mrs x1, mpidr_el1
    tst x1, #0xff                     // BCM2711 CPU index (Aff0)
    b.ne .Lpark
    mov x19, x0                        // preserve the firmware's DTB argument
    mrs x1, CurrentEL
    cmp x1, #8
    b.eq .Lfrom_el2
    cmp x1, #4
    b.eq .Lel1
    b .Lpark

.Lfrom_el2:
    mov x1, #(1 << 31)                 // HCR_EL2.RW: EL1 is AArch64
    msr hcr_el2, x1
    mov x1, #3                         // allow EL1 physical counter and timer access
    msr cnthctl_el2, x1
    msr cntvoff_el2, xzr
    ldr x1, =SCTLR_EL1_RESET
    msr sctlr_el1, x1
    mov x1, #0x3c5                     // EL1h, D/A/I/F masked
    msr spsr_el2, x1
    adr x1, .Lel1
    msr elr_el2, x1
    eret

.Lel1:
    ldr x1, =SCTLR_EL1_RESET
    msr sctlr_el1, x1
    isb
    msr spsel, #1
    adrp x1, __raspi4_stack_top
    add x1, x1, :lo12:__raspi4_stack_top
    mov sp, x1
    adrp x1, __raspi4_bss_start
    add x1, x1, :lo12:__raspi4_bss_start
    adrp x2, __raspi4_bss_end
    add x2, x2, :lo12:__raspi4_bss_end
.Lclear_bss:
    cmp x1, x2
    b.hs .Lenter_rust
    stp xzr, xzr, [x1], #16
    b .Lclear_bss
.Lenter_rust:
    mov x0, x19
    bl raspi4_kernel_main

.Lpark:
    wfe
    b .Lpark
.size _start, .-_start

// ARMv8.0 required-one bits for Cortex-A72; MMU, caches and big-endian mode are off.
.equ SCTLR_EL1_RESET, 0x30d00800
.ltorg
