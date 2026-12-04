// Programmes EL0 du lot 7.2a : chaque intervalle start/end est copiable seul.
// Adresses construites par movz/movk ; seules les branches internes sont relatives. Disposition : code 0x400000 (RX), données 0x401000 (RW), pile 0x4ff000..0x500000 (RW).

.section .rodata.el0_programs,"a"
.balign 4

// Prouve qu'exit transmet le code 42 depuis EL0.
.global el0_exit42_start, el0_exit42_end
el0_exit42_start:
    movz x0, #42
    movz x8, #0
    svc #0
el0_exit42_end:

// Prouve que trois yield préservent la capacité de lire puis retourner le pid.
.global el0_getpid_yield_start, el0_getpid_yield_end
el0_getpid_yield_start:
    movz x8, #1
    svc #0
    svc #0
    svc #0
    movz x8, #2
    svc #0
    movz x8, #0
    svc #0
el0_getpid_yield_end:

// Prouve que les numéros inconnus sur 64 bits et svc #5 retournent chacun -38.
.global el0_enosys_start, el0_enosys_end
el0_enosys_start:
    movz x8, #2
    movk x8, #1, lsl #32
    svc #0
    mov x19, x0
    movz x8, #0xffff
    movk x8, #0xffff, lsl #16
    movk x8, #0xffff, lsl #32
    movk x8, #0xffff, lsl #48
    svc #0
    mov x20, x0
    movz x8, #0
    svc #5
    mov x21, x0
    add x0, x19, x20
    add x0, x0, x21
    movz x8, #0
    svc #0
el0_enosys_end:

// Prouve que tous les GPR et le TLS commencent à zéro et que yield conserve le TLS.
.global el0_regs_clean_start, el0_regs_clean_end
el0_regs_clean_start:
    cbnz x0, .Lregs_clean_fail
    cbnz x1, .Lregs_clean_fail
    cbnz x2, .Lregs_clean_fail
    cbnz x3, .Lregs_clean_fail
    cbnz x4, .Lregs_clean_fail
    cbnz x5, .Lregs_clean_fail
    cbnz x6, .Lregs_clean_fail
    cbnz x7, .Lregs_clean_fail
    cbnz x8, .Lregs_clean_fail
    cbnz x9, .Lregs_clean_fail
    cbnz x10, .Lregs_clean_fail
    cbnz x11, .Lregs_clean_fail
    cbnz x12, .Lregs_clean_fail
    cbnz x13, .Lregs_clean_fail
    cbnz x14, .Lregs_clean_fail
    cbnz x15, .Lregs_clean_fail
    cbnz x16, .Lregs_clean_fail
    cbnz x17, .Lregs_clean_fail
    cbnz x18, .Lregs_clean_fail
    cbnz x19, .Lregs_clean_fail
    cbnz x20, .Lregs_clean_fail
    cbnz x21, .Lregs_clean_fail
    cbnz x22, .Lregs_clean_fail
    cbnz x23, .Lregs_clean_fail
    cbnz x24, .Lregs_clean_fail
    cbnz x25, .Lregs_clean_fail
    cbnz x26, .Lregs_clean_fail
    cbnz x27, .Lregs_clean_fail
    cbnz x28, .Lregs_clean_fail
    cbnz x29, .Lregs_clean_fail
    cbnz x30, .Lregs_clean_fail
    mrs x0, tpidr_el0
    cbnz x0, .Lregs_clean_fail
    movz x19, #0x1234
    msr tpidr_el0, x19
    movz x8, #1
    svc #0
    mrs x0, tpidr_el0
    cmp x0, x19
    b.ne .Lregs_clean_fail
    movz x0, #7
    movz x8, #0
    svc #0
.Lregs_clean_fail:
    movz x0, #1
    movz x8, #0
    svc #0
el0_regs_clean_end:

// Prouve qu'une boucle EL0 bornée peut être préemptée puis sortir normalement.
.global el0_spin_start, el0_spin_end
el0_spin_start:
    movz x0, #0xc6c0
    movk x0, #0x2d, lsl #16
.Lspin_loop:
    subs x0, x0, #1
    b.ne .Lspin_loop
    movz x8, #0
    svc #0
el0_spin_end:

// Prouve que ni la préemption ni les yield des autres ne corrompent x0 : le même décompte est tenu dans x0 et x19 (les yield
// des autres processus pendant que celui-ci est préempté ne doivent jamais toucher ses registres) ; exit(x0) si x0 == x19, sinon exit(1).
.global el0_counter_yield_start, el0_counter_yield_end
el0_counter_yield_start:
    movz x0, #0
    movz x19, #0
    movz x1, #0x27c0
    movk x1, #9, lsl #16
.Lcounter_yield_loop:
    add x0, x0, #1
    add x19, x19, #1
    cmp x0, x1
    b.lt .Lcounter_yield_loop
    cmp x0, x19
    b.ne .Lcounter_yield_bad
    movz x8, #0
    svc #0
.Lcounter_yield_bad:
    movz x0, #1
    movz x8, #0
    svc #0
el0_counter_yield_end:

// Prouve que 2000 yield successifs conservent le compteur utilisateur.
.global el0_yielder_start, el0_yielder_end
el0_yielder_start:
    movz x19, #2000
    movz x8, #1
.Lyielder_loop:
    svc #0
    subs x19, x19, #1
    b.ne .Lyielder_loop
    movz x0, #0
    movz x8, #0
    svc #0
el0_yielder_end:

// Prouve que les pages RW de données et de pile acceptent 16 mots de 64 bits.
.global el0_pattern_write_start, el0_pattern_write_end
el0_pattern_write_start:
    movz x0, #0xf00d
    movk x0, #0xcafe, lsl #16
    movk x0, #0xbeef, lsl #32
    movk x0, #0xdead, lsl #48
    movz x1, #0x1000
    movk x1, #0x40, lsl #16
    movz x2, #16
.Lpattern_write_data:
    str x0, [x1], #8
    subs x2, x2, #1
    b.ne .Lpattern_write_data
    movz x1, #0xf000
    movk x1, #0x4f, lsl #16
    movz x2, #16
.Lpattern_write_stack:
    str x0, [x1], #8
    subs x2, x2, #1
    b.ne .Lpattern_write_stack
    movz x0, #0
    movz x8, #0
    svc #0
el0_pattern_write_end:

// Prouve que les 16 premiers mots de données et de pile d'un processus sont zéro.
.global el0_pattern_read_start, el0_pattern_read_end
el0_pattern_read_start:
    movz x1, #0x1000
    movk x1, #0x40, lsl #16
    movz x2, #16
.Lpattern_read_data:
    ldr x0, [x1], #8
    cbnz x0, .Lpattern_read_fail
    subs x2, x2, #1
    b.ne .Lpattern_read_data
    movz x1, #0xf000
    movk x1, #0x4f, lsl #16
    movz x2, #16
.Lpattern_read_stack:
    ldr x0, [x1], #8
    cbnz x0, .Lpattern_read_fail
    subs x2, x2, #1
    b.ne .Lpattern_read_stack
    movz x0, #0
    b .Lpattern_read_exit
.Lpattern_read_fail:
    movz x0, #1
.Lpattern_read_exit:
    movz x8, #0
    svc #0
el0_pattern_read_end:

// Prouve qu'un processus peut céder une fois puis sortir avec zéro.
.global el0_yield_once_start, el0_yield_once_end
el0_yield_once_start:
    movz x8, #1
    svc #0
    movz x0, #0
    movz x8, #0
    svc #0
el0_yield_once_end:

// Prouve qu'une écriture EL0 dans le noyau tue uniquement le processus fautif.
.global el0_f_write_kernel_start, el0_f_write_kernel_end
el0_f_write_kernel_start:
    movz x1, #0
    movk x1, #0x4008, lsl #16
    movk x1, #0xff80, lsl #32
    movk x1, #0xffff, lsl #48
    str x0, [x1]
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_write_kernel_end:

// Prouve qu'une lecture EL0 du noyau tue uniquement le processus fautif.
.global el0_f_read_kernel_start, el0_f_read_kernel_end
el0_f_read_kernel_start:
    movz x1, #0
    movk x1, #0x4008, lsl #16
    movk x1, #0xff80, lsl #32
    movk x1, #0xffff, lsl #48
    ldr x0, [x1]
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_read_kernel_end:

// Prouve que la lecture EL0 du MMIO UART réservé au noyau est interdite.
.global el0_f_read_uart_start, el0_f_read_uart_end
el0_f_read_uart_start:
    movz x1, #0
    movk x1, #0x0900, lsl #16
    movk x1, #0xff80, lsl #32
    movk x1, #0xffff, lsl #48
    ldr x0, [x1]
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_read_uart_end:

// Prouve que la page RW de données ne peut pas être exécutée à EL0.
.global el0_f_exec_data_start, el0_f_exec_data_end
el0_f_exec_data_start:
    movz x0, #0x1000
    movk x0, #0x40, lsl #16
    br x0
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_exec_data_end:

// Prouve que la page RW de pile ne peut pas être exécutée à EL0.
.global el0_f_exec_stack_start, el0_f_exec_stack_end
el0_f_exec_stack_start:
    movz x0, #0xf000
    movk x0, #0x4f, lsl #16
    br x0
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_exec_stack_end:

// Prouve qu'une lecture de l'adresse nulle tue le processus.
.global el0_f_null_start, el0_f_null_end
el0_f_null_start:
    movz x1, #0
    ldr x0, [x1]
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_null_end:

// Prouve qu'une lecture de l'adresse non mappée 0x70000000 tue le processus.
.global el0_f_unmapped_start, el0_f_unmapped_end
el0_f_unmapped_start:
    movz x1, #0
    movk x1, #0x7000, lsl #16
    ldr x0, [x1]
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_unmapped_end:

// Prouve que le processus ne peut pas écrire dans sa propre page UserRx.
.global el0_f_write_own_rx_start, el0_f_write_own_rx_end
el0_f_write_own_rx_start:
    movz x1, #0
    movk x1, #0x40, lsl #16
    str x0, [x1]
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_write_own_rx_end:

// Prouve qu'une instruction FP interdite à EL0 tue le processus.
.global el0_f_fp_start, el0_f_fp_end
el0_f_fp_start:
    .inst 0x9e670000 // fmov d0, x0 (the softfloat target refuses the mnemonic)
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_fp_end:

// Prouve qu'une instruction indéfinie EL0 tue le processus.
.global el0_f_udf_start, el0_f_udf_end
el0_f_udf_start:
    udf #0
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_udf_end:

// Prouve qu'un point d'arrêt EL0 tue le processus sans arrêter le noyau.
.global el0_f_brk_start, el0_f_brk_end
el0_f_brk_start:
    brk #0
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_brk_end:

// Prouve que le compteur virtuel est inaccessible à EL0 avec CNTKCTL nul.
.global el0_f_mrs_cntvct_start, el0_f_mrs_cntvct_end
el0_f_mrs_cntvct_start:
    mrs x0, cntvct_el0
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_mrs_cntvct_end:

// Prouve que la lecture CTR à EL0 est piégée lorsque UCT vaut zéro.
.global el0_f_mrs_ctr_start, el0_f_mrs_ctr_end
el0_f_mrs_ctr_start:
    mrs x0, ctr_el0
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_mrs_ctr_end:

// Prouve que DC ZVA sur une page RW est piégé lorsque DZE vaut zéro.
.global el0_f_dc_zva_start, el0_f_dc_zva_end
el0_f_dc_zva_start:
    movz x0, #0x1000
    movk x0, #0x40, lsl #16
    dc zva, x0
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_dc_zva_end:

// Prouve que l'invalidation globale du cache d'instructions est interdite à EL0.
.global el0_f_ic_iallu_start, el0_f_ic_iallu_end
el0_f_ic_iallu_start:
    ic iallu
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_ic_iallu_end:

// Prouve qu'EL0 ne peut pas masquer les IRQ lorsque UMA vaut zéro.
.global el0_f_daifset_start, el0_f_daifset_end
el0_f_daifset_start:
    msr daifset, #2
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_daifset_end:

// Prouve que WFI à EL0 est piégé lorsque nTWI vaut zéro.
.global el0_f_wfi_start, el0_f_wfi_end
el0_f_wfi_start:
    wfi
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_wfi_end:

// Prouve qu'EL0 ne peut pas écrire le registre TLS en lecture seule.
.global el0_f_tpidrro_start, el0_f_tpidrro_end
el0_f_tpidrro_start:
    msr tpidrro_el0, x0
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_f_tpidrro_end:

// Prouve qu'exit(9) est accepté même avec SP_EL0 pointant dans le noyau.
.global el0_f_sp_kernel_svc_start, el0_f_sp_kernel_svc_end
el0_f_sp_kernel_svc_start:
    movz x1, #0
    movk x1, #0x4010, lsl #16
    movk x1, #0xff80, lsl #32
    movk x1, #0xffff, lsl #48
    mov sp, x1
    movz x0, #9
    movz x8, #0
    svc #0
el0_f_sp_kernel_svc_end:

// Prouve que SA0 piège un accès via SP non aligné sur 16 octets (EC 0x26).
.global el0_unaligned_sp_start, el0_unaligned_sp_end
el0_unaligned_sp_start:
    movz x1, #0xff08
    movk x1, #0x4f, lsl #16
    mov sp, x1
    ldr x0, [sp]
    movz x0, #99 // survived the faulting instruction: report it instead of hanging
    movz x8, #0
    svc #0
el0_unaligned_sp_end:

// Table (start, end) des programmes, dans l'ordre de `el0_programs.list` ; lue par les auto-tests du noyau.
.global el0_program_table
.balign 8
el0_program_table:
.irp name, exit42, getpid_yield, enosys, regs_clean, spin, counter_yield, yielder, pattern_write, pattern_read, yield_once, f_write_kernel, f_read_kernel, f_read_uart, f_exec_data, f_exec_stack, f_null, f_unmapped, f_write_own_rx, f_fp, f_udf, f_brk, f_mrs_cntvct, f_mrs_ctr, f_dc_zva, f_ic_iallu, f_daifset, f_wfi, f_tpidrro, f_sp_kernel_svc, unaligned_sp
    .quad el0_\name\()_start, el0_\name\()_end
.endr
