// PC bootstrap. Both Multiboot images enter at CPL0 in 32-bit protected mode.
#ifdef PC_USER_MODULE
#include "user_module.h"
#endif
.section .multiboot,"a"
.balign 4
.equ REQUEST_MEMORY_INFO, 1 << 1
.long 0x1badb002, REQUEST_MEMORY_INFO, -(0x1badb002 + REQUEST_MEMORY_INFO)

.text
.code32
.equ INFO_HAS_MEMORY_MAP, 1 << 6
.equ INFO_MAP_LENGTH, 44
.equ INFO_MAP_ADDRESS, 48
.equ INFO_BYTES_NEEDED, 52

// Before using the bootstrap stack, exclude overlapping Multiboot metadata.
.macro check_boot_buffer address, size
    test \address, \address
    jz invalid_memory
    mov \address, %eax
    add \size, %eax
    jc invalid_memory
    cmp $image_start, %eax
    jbe 1f
    cmp $stack_top, \address
    jb invalid_memory
1:
.endm

.global _start
_start:
    cli
    cld
    lgdt gdt_pointer
    ljmp $8, $segments_ready
segments_ready:
    mov $16, %dx
    mov %dx, %ds
    mov %dx, %es
    mov %dx, %ss
    mov $stack_top, %esp
    cmp $0x2badb002, %eax
    jne invalid_boot
    check_boot_buffer %ebx, $INFO_BYTES_NEEDED
    testl $INFO_HAS_MEMORY_MAP, (%ebx)
    jz invalid_memory
    mov INFO_MAP_ADDRESS(%ebx), %ecx
    mov INFO_MAP_LENGTH(%ebx), %edx
    check_boot_buffer %ecx, %edx
    push $stack_top
    push $image_start
    push %edx
    push %ecx
    call pc_memory_covers_image
    add $16, %esp
    test %al, %al
    jz invalid_memory
#ifdef PC_USER_MODULE
    call pc_clear_user_pages
    sub $12, %esp
    push %ebx
    call pc_prepare_user
    add $16, %esp
    test %eax, %eax
    jz invalid_module
    mov %eax, pc_user_ip
    call pc_prepare_user_stack
#endif
    // Check for CPUID by toggling the ID bit before issuing the instruction.
    pushfl
    pop %eax
    mov %eax, %ecx
    xor $(1 << 21), %eax
    push %eax
    popfl
    pushfl
    pop %eax
    push %ecx
    popfl
    xor %ecx, %eax
    test $(1 << 21), %eax
    jz unsupported_cpu
    xor %eax, %eax
    cpuid
    cmp $1, %eax
    jb unsupported_cpu
    mov $1, %eax
    cpuid
#ifdef PC_USER_MODULE
    mov %edx, %ebx
#endif
    and $0x60, %edx              // PAE and MSR
    cmp $0x60, %edx
    jne unsupported_cpu
#ifdef PC_USER_MODULE
    mov %ebx, %eax
    and $0x07000001, %eax        // FPU, FXSR, SSE, SSE2
    cmp $0x07000001, %eax
    jne unsupported_cpu
    // Disable any firmware-configured SYSENTER path, when implemented.
    test $(1 << 11), %ebx
    jz 1f
    mov $0x174, %ecx
    xor %eax, %eax
    xor %edx, %edx
    wrmsr
1:
#endif
    mov $0x80000000, %eax
    cpuid
    cmp $0x80000001, %eax
    jb unsupported_cpu
    mov $0x80000001, %eax
    cpuid
    test $(1 << 20), %edx         // NX
    jz unsupported_cpu
#if PC64
    test $(1 << 29), %edx         // long mode
    jz unsupported_cpu
#endif
#ifdef PC_NETWORK
    // Both architectures still use the i386 calling convention here.
    call pc_has_virtio_net
    mov %al, pc_net_present
#endif
    call prepare_idt
    // The loader zero-initializes .bss. Map only pages occupied by this image.
    mov $image_start, %eax
map_next:
    cmp $stack_guard, %eax
    je advance
#ifdef PC_USER_MODULE
    // Backing frames are exclusive to the user mapping.
    cmp $user_text_backing, %eax
    je advance
    cmp $user_stack_backing, %eax
    je advance
#endif
    mov %eax, %edi
    shr $12, %edi
    mov %eax, %ebx
    or $1, %ebx                  // present, supervisor-only
    xor %edx, %edx
    cmp $ro_start, %eax
    jb set_pte
    mov $0x80000000, %edx         // NX in the high half of the PTE
    cmp $rw_start, %eax
    jb set_pte
    or $2, %ebx
set_pte:
    mov %ebx, pages(,%edi,8)
    mov %edx, pages+4(,%edi,8)
advance:
    add $4096, %eax
    cmp $stack_top, %eax
    jb map_next
    movl $(pages + 3), directory
#if PC64
#ifdef PC_USER_MODULE
    movl $(user_text_backing + 5), user_pages + 8
    movl $(user_stack_backing + 7), user_pages + 24
    movl $0x80000000, user_pages + 28
    movl $(user_pages + 7), directory + 16
    movl $(directory + 7), pdpt
    movl $(pdpt + 7), pml4
#else
    movl $(directory + 3), pdpt
    movl $(pdpt + 3), pml4
#endif
    mov $pml4, %ebx
#else
    movl $(directory + 1), pdpt   // R/W is reserved in a legacy PAE PDPTE
    mov $pdpt, %ebx
#endif
    mov %cr4, %eax
    or $(1 << 5), %eax
    mov %eax, %cr4
    mov %ebx, %cr3
    mov $0xc0000080, %ecx
    rdmsr
#ifdef PC_USER_MODULE
    and $~((1 << 14) | 1), %eax  // full FXRSTOR at CPL0, and no SYSCALL
#endif
    or $(1 << 11), %eax
#if PC64
    or $(1 << 8), %eax
#endif
    wrmsr
    mov %cr0, %eax
    or $0x80010000, %eax         // paging + supervisor write protection
    mov %eax, %cr0
#if PC64
    ljmp $24, $pc_main
#else
    jmp pc_main
#endif

invalid_boot:
    mov $msg_invalid, %esi
    jmp reject
invalid_memory:
    mov $msg_memory, %esi
    jmp reject
#ifdef PC_USER_MODULE
invalid_module:
    mov $msg_user_module, %esi
    jmp reject
#endif
unsupported_cpu:
    mov $msg_cpu, %esi
reject:
    call print32
    mov $0x11, %eax
    outl %eax, $0xf4
1:  hlt
    jmp 1b

// The QEMU regression runner captures port E9 and enables isa-debug-exit.
print32:
    lodsb
    test %al, %al
    jz 1f
    outb %al, $0xe9
    jmp print32
1:  ret

.section .rodata,"a"
#ifdef PC_USER_MODULE
msg_user_module:
    .ascii "REFUS MODULE "
    .ascii PC_USER_FORMAT
    .asciz "\n"
.data
#endif
.balign 8
gdt:
    .quad 0, 0x00cf9b000000ffff, 0x00cf93000000ffff, 0x00af9b000000ffff
#ifdef PC_USER_MODULE
    .quad 0x00affb000000ffff, 0x00cff3000000ffff
    .global pc_tss_descriptor
pc_tss_descriptor:
    .word 103, 0
    .byte 0, 0x89, 0, 0
    .quad 0
#endif
gdt_pointer:
    .word . - gdt - 1
    .long gdt
msg_invalid: .asciz "REFUS MULTIBOOT\n"
msg_memory: .asciz "REFUS MEMOIRE\n"
msg_cpu: .asciz "REFUS CPU\n"

#ifdef PC_NETWORK
.data
.global pc_net_present
pc_net_present: .byte 0
#endif
.bss
.balign 4096
pages:     .skip 4096
directory: .skip 4096
pdpt:      .skip 4096
#if PC64
pml4:      .skip 4096
#endif
#ifdef PC_USER_MODULE
user_pages: .skip 4096
#endif
