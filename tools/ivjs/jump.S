// AAPCS64 soft float. No SIMD state is enabled in ivOS.
.text
.global setjmp
setjmp:
    stp x19,x20,[x0]
    stp x21,x22,[x0,#16]
    stp x23,x24,[x0,#32]
    stp x25,x26,[x0,#48]
    stp x27,x28,[x0,#64]
    stp x29,x30,[x0,#80]
    mov x9,sp
    str x9,[x0,#96]
    mov w0,wzr
    ret
.global longjmp
longjmp:
    ldp x19,x20,[x0]
    ldp x21,x22,[x0,#16]
    ldp x23,x24,[x0,#32]
    ldp x25,x26,[x0,#48]
    ldp x27,x28,[x0,#64]
    ldp x29,x30,[x0,#80]
    ldr x9,[x0,#96]
    mov sp,x9
    cmp w1,#0
    csinc w0,w1,wzr,ne
    ret
