// Register preservation across a context switch: fill x1..x30 and NZCV with a pattern, yield through `svc #0`
// (another thread runs and clobbers every register), then verify the pattern. u64 regcheck_X(void): returns a
// mismatch bitmask (bit n = xn, bit 0 = NZCV, bit 31 = SP). x0 and x9 are not covered.
.section .text.regcheck,"ax"
.macro FILLR reg, value
    movz \reg, #((\value) & 0xffff)
    movk \reg, #(((\value) >> 16) & 0xffff), lsl 16
    movk \reg, #(((\value) >> 32) & 0xffff), lsl 32
    movk \reg, #(((\value) >> 48) & 0xffff), lsl 48
.endm
.macro CHECKR n, pattern
    FILLR x9, (\pattern * \n)
    cmp x\n, x9
    b.eq 3f
    orr x0, x0, #(1 << \n)
3:
.endm
.macro REGCHECK name, pattern, nzcv
.global \name
.type \name,%function
\name:
    stp x29, x30, [sp, #-112]!
    stp x18, x19, [sp, #16]
    stp x20, x21, [sp, #32]
    stp x22, x23, [sp, #48]
    stp x24, x25, [sp, #64]
    stp x26, x27, [sp, #80]
    str x28, [sp, #96]
    add x0, sp, #112
    str x0, [sp, #104]
    .irp n,1,2,3,4,5,6,7,8,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30
    FILLR x\n, (\pattern * \n)
    .endr
    movz x0, #\nzcv, lsl 16
    msr nzcv, x0
    svc #0
    mrs x9, nzcv
    and x9, x9, #0xf0000000
    movz x0, #\nzcv, lsl 16
    cmp x9, x0
    cset x0, ne
    .irp n,1,2,3,4,5,6,7,8,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30
    CHECKR \n, \pattern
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
.size \name, .-\name
.endm
REGCHECK regcheck_a, 0x0103070b0d111317, 0xa000
REGCHECK regcheck_b, 0x0505050505050505, 0x5000
