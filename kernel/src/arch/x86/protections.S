// Run each access on the guest CPU. Only the intended #PF can resume a probe.
// EBX = expected CR2, EDI = saved IP, EDX = error code, EBP = continuation.
#ifdef PC_USER_MODULE
#include "user_module.h"
#endif
#if PC64
#define GATE_SIZE 16
#define CODE_SELECTOR 24
#else
#define GATE_SIZE 8
#define CODE_SELECTOR 8
#endif
.text
.code32
// Fill the exception gates before the IDT becomes read-only.
.global prepare_idt
prepare_idt:
    mov $exception_entries, %esi
    mov $idt, %edi
    mov $((exception_entries_end - exception_entries) / 4), %ecx
1:  lodsl
    test %eax, %eax
    jz 2f
    mov %ax, (%edi)
    movw $CODE_SELECTOR, 2(%edi)
    movw $0x8e00, 4(%edi)        // present, CPL0 interrupt gate
    shr $16, %eax
    mov %ax, 6(%edi)             // the linker keeps all handlers below 2 MiB
2:  add $GATE_SIZE, %edi
    loop 1b
#ifdef PC_USER_MODULE
    mov $pc_user_exit, %eax
    mov $(idt + PC_EXIT_VECTOR * GATE_SIZE), %edi
    mov %ax, (%edi)
    movw $CODE_SELECTOR, 2(%edi)
    movw $0xee00, 4(%edi)        // present interrupt gate, callable from CPL3
    shr $16, %eax
    mov %ax, 6(%edi)
#endif
    ret

#if PC64
.code64
#endif
.global pc_main
pc_main:
    mov $stack_top, %esp
    xor %ebp, %ebp
    mov $idt_pointer, %edi
    lidt (%edi)

    mov $0xc0000080, %ecx
    rdmsr
    and $0xc00, %eax             // EFER.NXE and EFER.LMA
#if PC64
    cmp $0xc00, %eax
#else
    cmp $0x800, %eax
#endif
    jne unexpected
    mov %cs, %ax
    cmp $CODE_SELECTOR, %ax
    jne unexpected
    mov $msg_mode, %esi
    call print
#ifdef PC_DIAGNOSTIC
    // Diagnostics only. Reaching the next instruction is a failed test.
    std                         // exercise printing with DF set in the fault context
#if PC_DIAGNOSTIC == 6
    ud2
#elif PC_DIAGNOSTIC == 13
    mov $0xfff8, %ax             // selector outside the GDT
    mov %ax, %ds
#else
#error Unsupported PC exception diagnostic
#endif
    jmp unexpected
#endif
    // A permitted write must also succeed before testing denied accesses.
    mov $scratch, %ebx
    movl $0x49564f53, (%ebx)
    cmpl $0x49564f53, (%ebx)
    jne unexpected

    mov $text_sentinel, %ebx
    mov $write_text, %edi
    mov $3, %edx                 // supervisor write to a present page
    mov $text_verified, %ebp
write_text:
    movb $0x90, (%ebx)
    jmp unexpected
text_verified:
    mov $msg_text, %esi
    call print

    mov $(idt + 14 * GATE_SIZE), %ebx
    mov $write_gate, %edi
    mov $3, %edx
    mov $idt_verified, %ebp
write_gate:
    orb $0, (%ebx)
    jmp unexpected
idt_verified:
    mov $msg_idt, %esi
    call print

    mov $data_target, %ebx
    mov %ebx, %edi               // saved IP is the attempted fetch address
    mov $17, %edx                // instruction fetch from a present NX page
    mov $nx_verified, %ebp
#if PC64
    jmp *%rbx
#else
    jmp *%ebx
#endif
nx_verified:
    mov $msg_nx, %esi
    call print

    xor %ebx, %ebx
    mov $read_null, %edi
    xor %edx, %edx               // supervisor read from an absent page
    mov $null_verified, %ebp
read_null:
    mov (%ebx), %eax
    jmp unexpected
null_verified:
    mov $msg_null, %esi
    call print

    mov $stack_guard, %ebx
    mov $read_guard, %edi
    xor %edx, %edx
    mov $guard_verified, %ebp
read_guard:
    mov (%ebx), %eax
    jmp unexpected
guard_verified:
    xor %ebp, %ebp
    mov $msg_guard, %esi
    call print
#ifdef PC_USER_MODULE
    jmp pc_user_enter
#endif
    mov $msg_done, %esi
    call print
#ifdef PC_NETWORK
    mov $msg_no_net, %esi
    cmpb $0, pc_net_present
    je 1f
    mov $msg_net, %esi
1:  call print
#endif
    mov $0x10, %eax
    jmp finish

page_fault:
#ifdef PC_USER_MODULE
    testb $3, 16(%rsp)            // saved CS follows the error code and RIP
    jnz pc_user_page_fault
#endif
    test %ebp, %ebp
    jz unexpected
#if PC64
    mov %cr2, %rax
    cmp %rax, %rbx
    jne unexpected
    cmp %rdx, (%rsp)
    jne unexpected
    cmp %rdi, 8(%rsp)
    jne unexpected
    mov %rbp, 8(%rsp)
    xor %ebp, %ebp
    add $8, %rsp
    iretq
#else
    mov %cr2, %eax
    cmp %eax, %ebx
    jne unexpected
    cmp %edx, (%esp)
    jne unexpected
    cmp %edi, 4(%esp)
    jne unexpected
    mov %ebp, 4(%esp)
    xor %ebp, %ebp
    add $4, %esp
    iret
#endif

.macro fatal_gate vector
fatal_\vector:
    mov $\vector, %edx
    jmp fatal_exception
.endm

.irp vector, 0,1,3,4,5,6,7,10,11,12,13,16,17,19
    fatal_gate \vector
.endr

fatal_exception:
    // Error-code and no-error-code frames both remain untouched. Never IRET.
    cld
    mov $msg_exception, %esi
    call print
    mov $hex_digits, %ecx
    mov %edx, %eax
    shr $4, %eax
    movb (%ecx,%eax), %al
    outb %al, $0xe9
    and $15, %edx
    movb (%ecx,%edx), %al
    outb %al, $0xe9
    mov $10, %al
    outb %al, $0xe9
    mov $0x13, %eax
    jmp finish

unexpected:
    mov $msg_failure, %esi
    call print
    mov $0x12, %eax
#ifdef PC_USER_MODULE
.global pc_finish
pc_finish:
#endif
finish:
    outl %eax, $0xf4
1:  cli
    hlt
    jmp 1b
#ifdef PC_USER_MODULE
.global pc_print
pc_print:
#endif
print:
    lodsb
    test %al, %al
    jz 1f
    outb %al, $0xe9
    jmp print
1:  ret
text_sentinel: nop

.section .rodata,"a"
idt_pointer:
    .word 256 * GATE_SIZE - 1
    .long idt
#if PC64
    .long 0
msg_mode: .asciz "MODE 64\n"
#else
msg_mode: .asciz "MODE 32\n"
#endif
msg_text: .asciz "PASS code lecture seule\n"
.balign 4
exception_entries:
    .long fatal_0, fatal_1, 0, fatal_3, fatal_4, fatal_5, fatal_6, fatal_7
    .long 0, 0, fatal_10, fatal_11, fatal_12, fatal_13, page_fault, 0
    .long fatal_16, fatal_17, 0, fatal_19
exception_entries_end:
// NMI, #DF and #MC need separate emergency handling. Their gates stay absent.
.balign 16
idt: .zero 256 * GATE_SIZE
msg_idt: .asciz "PASS table interruptions lecture seule\n"
msg_nx: .asciz "PASS donnees NX\n"
msg_null: .asciz "PASS page nulle\n"
msg_guard: .asciz "PASS garde de pile\n"
msg_done: .asciz "PASS demarrage PC\n"
#ifdef PC_NETWORK
msg_net: .asciz "PCI virtio-net present\n"
msg_no_net: .asciz "PCI virtio-net absent\n"
#endif
msg_failure: .asciz "ECHEC protection\n"
msg_exception: .asciz "EXCEPTION PC vecteur=0x"
hex_digits: .ascii "0123456789abcdef"

.data
data_target:                     // An accidental executable mapping must fail the test.
    .byte 0xe9
    .long unexpected - . - 4
.bss
.balign 16
scratch: .skip 4
