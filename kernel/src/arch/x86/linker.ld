OUTPUT_FORMAT(elf32-i386)
ENTRY(_start)
PHDRS {
    code PT_LOAD FLAGS(5);
    constants PT_LOAD FLAGS(4);
    writable PT_LOAD FLAGS(6);
}
SECTIONS {
    . = 1M;
    image_start = .;
    .text : { KEEP(*(.multiboot)) *(.text*) } :code
    . = ALIGN(4096);
    ro_start = .;
    .rodata : { *(.rodata*) } :constants
    . = ALIGN(4096);
    rw_start = .;
    .data : { *(.data*) } :writable
    .bss (NOLOAD) : { *(.bss*) } :writable
    . = ALIGN(4096);
    stack_guard = .;
    .stack (NOLOAD) : { . += 4096 + 16384; } :writable
    stack_top = .;
    ASSERT(stack_top <= 2M, "PC bootstrap exceeds first page table")
    /DISCARD/ : { *(.note*) *(.comment*) }
}
