// Deliberate faulting accesses for the MMU scenarios. Named sites let the host
// check ELR, and assembly keeps the compiler from removing or pre-checking them.
.section .text.faults,"ax"
.global fault_store
.global fault_store_site
.global fault_load
.global fault_load_site
.global fault_call
.global test_text_target
.global overflow_recurse
.global overflow_site
.type fault_store,%function
fault_store:
fault_store_site:
    strb wzr, [x0]
    ret
.size fault_store, .-fault_store
.type fault_load,%function
fault_load:
fault_load_site:
    ldrb w0, [x0]
    ret
.size fault_load, .-fault_load
.type fault_call,%function
fault_call:
    stp x30, xzr, [sp, #-16]!
    blr x0
    ldp x30, xzr, [sp], #16
    ret
.size fault_call, .-fault_call
// A harmless instruction whose page must be read-only: the write-to-text target.
.type test_text_target,%function
test_text_target:
    nop
    ret
.size test_text_target, .-test_text_target
// Unbounded recursion with a fixed 64-byte frame: the first access of each call is a pre-indexed store,
// so the overflow is always a write fault with ELR at `overflow_site`.
.type overflow_recurse,%function
overflow_recurse:
overflow_site:
    stp x29, x30, [sp, #-64]!
    mov x29, sp
    bl overflow_recurse
    ldp x29, x30, [sp], #64
    ret
.size overflow_recurse, .-overflow_recurse
