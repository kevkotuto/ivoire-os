#include "user_module.h"

.text
.code64
.global pc_user_enter
pc_user_enter:
    mov $user_tss, %eax
    mov %ax, pc_tss_descriptor + 2(%rip)
    shr $16, %eax
    mov %al, pc_tss_descriptor + 4(%rip)
    mov %ah, pc_tss_descriptor + 7(%rip)
    mov $PC_TSS_SELECTOR, %ax
    ltr %ax
    call pc_init_user_fpu

    // La trame d'entrée appartient au noyau. RFLAGS=2 fixe IF et IOPL à zéro.
    pushq $PC_USER_SS
    pushq $(PC_USER_STACK_TOP - 40)
    pushq $2
    pushq $PC_USER_CS
    mov pc_user_ip(%rip), %eax
    push %rax
    mov $PC_USER_SS, %ax
    mov %ax, %ds
    mov %ax, %es
    xor %eax, %eax
    mov %ax, %fs
    mov %ax, %gs
    xor %edx, %edx
#ifdef PC_USER_SANITIZE_TEST
    mov $4096, %eax             // valeur non sensible pour éprouver le nettoyage des bases
    mov $0xc0000100, %ecx
    wrmsr
    inc %ecx
    wrmsr
    xor %eax, %eax
#endif
    mov $0xc0000100, %ecx       // FS_BASE, GS_BASE et KERNEL_GS_BASE
    wrmsr
    inc %ecx
    wrmsr
    inc %ecx
    wrmsr
    xor %ebx, %ebx
    xor %ecx, %ecx
    xor %edx, %edx
    xor %esi, %esi
    xor %edi, %edi
    xor %ebp, %ebp
    xor %r8d, %r8d
    xor %r9d, %r9d
    xor %r10d, %r10d
    xor %r11d, %r11d
    xor %r12d, %r12d
    xor %r13d, %r13d
    xor %r14d, %r14d
    xor %r15d, %r15d
    iretq

pc_init_user_fpu:
    mov %cr0, %rax
    and $~((1 << 2) | (1 << 3)), %rax // EM, TS
    or $((1 << 1) | (1 << 5)), %rax   // MP, NE
    mov %rax, %cr0
    mov %cr4, %rax
    and $~(1 << 18), %rax             // XSAVE/AVX restent indisponibles
    or $((1 << 9) | (1 << 10)), %rax  // OSFXSR, OSXMMEXCPT
    mov %rax, %cr4
#ifdef PC_USER_SANITIZE_TEST
    fninit
    .rept 8
        fldl test_fpu_value(%rip)
    .endr
    .irp register, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
        pcmpeqd %xmm\register, %xmm\register
    .endr
    ldmxcsr test_mxcsr(%rip)
#endif
    fxrstor64 initial_fpu(%rip)
    // Réinitialise aussi les pointeurs x87 que certains AMD ignorent dans FXRSTOR.
    fninit
    ret

.global pc_user_exit
pc_user_exit:
    cld
    // Se fier au CS de la trame machine sur la pile RSP0, jamais à une valeur passée par le programme.
    cmpq $PC_USER_CS, 8(%rsp)
    jne bad_exit
    cmpq $PC_USER_SS, 32(%rsp)
    jne bad_exit
    cmpq $(PC_USER_RETURN + 2), (%rsp)
    jne bad_exit
    cmpq $(PC_USER_STACK_TOP - 32), 24(%rsp)
    jne bad_exit
    testq $0x3000, 16(%rsp)
    jnz bad_exit
    mov %eax, %ebx
    mov $msg_exit, %esi
    call pc_print
    call hex_line
    mov $0x10, %eax
    jmp pc_finish

bad_exit:
    mov $msg_bad, %esi
    call pc_print
    mov $0x12, %eax
    jmp pc_finish

.global pc_user_page_fault
pc_user_page_fault:
    cld
    mov (%rsp), %ebx
    mov $msg_fault, %esi
    call pc_print
    call hex_line
    mov $0x13, %eax
    jmp pc_finish

hex_line:
    mov $digits, %esi
    mov $8, %ecx
1:  rol $4, %ebx
    mov %ebx, %eax
    and $15, %eax
    movb (%rsi,%rax), %al
    outb %al, $0xe9
    loop 1b
    mov $10, %al
    outb %al, $0xe9
    ret

.section .rodata,"a"
msg_exit:
    .ascii PC_USER_FORMAT
    .asciz " CPL3 retour=0x"
msg_bad:
    .ascii "ECHEC PORTE "
    .ascii PC_USER_FORMAT
    .asciz "\n"
msg_fault:
    .ascii PC_USER_FORMAT
    .asciz " CPL3 faute page code=0x"
digits: .ascii "0123456789abcdef"

.balign 16
initial_fpu:
    .word 0x037f                // x87 FCW
    .zero 22
    .long 0x1f80               // MXCSR
    .zero 484                  // registres x87/MMX et XMM, espace réservé
#ifdef PC_USER_SANITIZE_TEST
test_mxcsr: .long 0x3f80
.balign 8
test_fpu_value: .quad 0x3ff0000000000000
#endif

.data
.balign 16
user_tss:
    .long 0                      // offset 4 : RSP0
    .long stack_top, 0
    .zero 90
    .word 104                    // bitmap I/O au-delà de la limite du TSS
.global pc_user_ip
pc_user_ip: .long 0

.bss
.balign 4096
.global user_text_backing
user_text_backing: .skip 4096
.global user_stack_backing
user_stack_backing: .skip 4096

.text
.code32
.global pc_clear_user_pages
pc_clear_user_pages:
    cld
#ifdef PC_USER_SANITIZE_TEST
    mov $0xa5a5a5a5, %eax
    call fill_user_pages
#endif
    xor %eax, %eax
fill_user_pages:
    mov $user_text_backing, %edi
    mov $(4096 / 4), %ecx
    rep stosl
    mov $user_stack_backing, %edi
    mov $(4096 / 4), %ecx
    rep stosl
    ret

.global pc_prepare_user_stack
pc_prepare_user_stack:
    // Un retour MS x64 consomme huit octets ; les 32 suivants servent de shadow space.
    movl $PC_USER_RETURN, user_stack_backing + 4096 - 40
    movl $0x0b0f80cd, user_text_backing + PC_USER_TEXT_LIMIT // INT 0x80 suivi de UD2
    ret
