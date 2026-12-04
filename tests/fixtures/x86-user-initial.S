// Sonde commune aux exécutables PE et Mach-O. Ne retourne qu'un code de vérification.
#ifdef __APPLE__
#define ENTRY _entry
#else
#define ENTRY entry
#endif

.text
.global ENTRY
ENTRY:
    or %rbx, %rax
    or %rcx, %rax
    or %rdx, %rax
    or %rsi, %rax
    or %rdi, %rax
    or %rbp, %rax
    or %r8, %rax
    or %r9, %rax
    or %r10, %rax
    or %r11, %rax
    or %r12, %rax
    or %r13, %rax
    or %r14, %rax
    or %r15, %rax
    jnz .Lgpr
    cmpq $0x403fd8, %rsp
    jne .Lmemory
    cmpq $0x401ff8, (%rsp)
    jne .Lmemory

    // Pile entière, hors l'adresse de retour installée par le noyau.
    mov $0x403000, %edi
    mov $4056, %ecx
    repe scasb
    jne .Lmemory
    lea 8(%rsp), %rdi
    mov $32, %ecx
    repe scasb
    jne .Lmemory
    cmpq $0, %fs:0x403000
    jne .Lmemory
    cmpq $0, %gs:0x403000
    jne .Lmemory

    // Préfixe (Mach-O) et suffixe du code, hors les quatre octets du retour.
    lea ENTRY(%rip), %rcx
    sub $0x401000, %rcx
    jz .Lsuffix
    mov $0x401000, %edi
    repe scasb
    jne .Lmemory
.Lsuffix:
    lea .Lend(%rip), %rdi
    mov $0x401ff8, %ecx
    sub %rdi, %rcx
    repe scasb
    jne .Lmemory
    cmpl $0, 0x401ffc
    jne .Lmemory

    sub $520, %rsp              // FXSAVE exige un tampon de 16 octets aligné.
    fxsave64 (%rsp)
    cmpw $0x037f, (%rsp)
    jne .Lfpu
    cmpw $0, 2(%rsp)            // x87 FSW
    jne .Lfpu
    cmpb $0, 4(%rsp)            // x87 FTW abrégé (tous les registres vides)
    jne .Lfpu
    cmpw $0, 6(%rsp)
    jne .Lfpu
    cmpq $0, 8(%rsp)
    jne .Lfpu
    cmpq $0, 16(%rsp)
    jne .Lfpu
    cmpl $0x1f80, 24(%rsp)      // MXCSR
    jne .Lfpu
    lea 32(%rsp), %rdi
    mov $8, %ecx
.Lx87:
    cmpq $0, (%rdi)
    jne .Lfpu
    cmpw $0, 8(%rdi)
    jne .Lfpu
    add $16, %rdi
    loop .Lx87
    lea 160(%rsp), %rdi
    mov $256, %ecx
    repe scasb                   // XMM0 à XMM15
    jne .Lfpu
    add $520, %rsp
    mov $0x5a, %eax
    ret
.Lfpu:
    add $520, %rsp
    mov $3, %eax
    ret
.Lmemory:
    mov $2, %eax
    ret
.Lgpr:
    mov $1, %eax
    ret
.Lend:
