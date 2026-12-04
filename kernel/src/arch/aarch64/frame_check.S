// Interrupt-frame integrity check: fill registers with distinct patterns, take a timer IRQ while spinning,
// then verify that the vector's SAVE_FRAME/RESTORE_FRAME/eret returned every register, NZCV and SP intact.
// u64 irq_frame_check(const u32 *ticks): returns a mismatch bitmask (bit n = xn, bit 0 = NZCV, bit 31 = SP).
// x0 (loop variable) and x9 (pointer, then scratch) are not covered. The caller arms the timer first.
.section .text.irqtest,"ax"
.global irq_frame_check
.type irq_frame_check,%function
.macro FILL reg, value
    movz \reg, #((\value) & 0xffff)
    movk \reg, #(((\value) >> 16) & 0xffff), lsl 16
    movk \reg, #(((\value) >> 32) & 0xffff), lsl 32
    movk \reg, #(((\value) >> 48) & 0xffff), lsl 48
.endm
.macro CHECK n
    FILL x9, 0x0101010101010101 * \n
    cmp x\n, x9
    b.eq 3f
    orr x0, x0, #(1 << \n)
3:
.endm
irq_frame_check:
    stp x29, x30, [sp, #-112]!
    stp x18, x19, [sp, #16]
    stp x20, x21, [sp, #32]
    stp x22, x23, [sp, #48]
    stp x24, x25, [sp, #64]
    stp x26, x27, [sp, #80]
    str x28, [sp, #96]
    mov x9, x0
    add x0, sp, #112
    str x0, [sp, #104]
    .irp n,1,2,3,4,5,6,7,8,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30
    FILL x\n, 0x0101010101010101 * \n
    .endr
    movz x0, #0xa000, lsl 16
    msr nzcv, x0
    msr daifclr, #2
    isb
1:  ldr w0, [x9]
    cbz w0, 1b
    msr daifset, #2
    isb
    mrs x9, nzcv
    and x9, x9, #0xf0000000
    movz x0, #0xa000, lsl 16
    cmp x9, x0
    cset x0, ne
    .irp n,1,2,3,4,5,6,7,8,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30
    CHECK \n
    .endr
    add x9, sp, #112
    ldr x10, [sp, #104]
    cmp x9, x10
    b.eq 4f
    orr x0, x0, #(1 << 31)
4:
    ldp x18, x19, [sp, #16]
    ldp x20, x21, [sp, #32]
    ldp x22, x23, [sp, #48]
    ldp x24, x25, [sp, #64]
    ldp x26, x27, [sp, #80]
    ldr x28, [sp, #96]
    ldp x29, x30, [sp], #112
    ret
.size irq_frame_check, .-irq_frame_check
