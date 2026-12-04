/* Higher-half kernel. Physical layout: image at 0x40080000; virtual address = KERNEL_BASE + physical.
   Only the boot page (entry, early page tables, TTBR1 switch routine) is linked at its physical address. */
KERNEL_BASE = 0xFFFFFF8000000000;
__kernel_base = KERNEL_BASE;
ENTRY(_start)
PHDRS {
  boot PT_LOAD FLAGS(5);
  text PT_LOAD FLAGS(5);
  rodata PT_LOAD FLAGS(4);
  data PT_LOAD FLAGS(6);
}
SECTIONS {
  . = 0x40080000;
  __boot_start = .;
  .text.boot : { KEEP(*(.text.boot)) } :boot
  __boot_end = .;
  . = ALIGN(4096);
  /* Everything below lives at KERNEL_BASE + its physical address. */
  __image_start = KERNEL_BASE + 0x40080000;
  . = KERNEL_BASE + .;
  .text : AT(ADDR(.text) - KERNEL_BASE) ALIGN(16) {
    KEEP(*(.text.vectors))
    *(.text .text.*)
  } :text
  . = ALIGN(4096);
  __text_end = .;
  .rodata : AT(ADDR(.rodata) - KERNEL_BASE) { *(.rodata .rodata.*) } :rodata
  . = ALIGN(4096);
  __rodata_end = .;
  __data_start = .;
  .data : AT(ADDR(.data) - KERNEL_BASE) {
    KEEP(*(.data.boot_probes))
    KEEP(*(.data.fatal))
    *(.data .data.*)
  } :data
  __data_end = .;
  . = ALIGN(16);
  .bss (NOLOAD) : AT(ADDR(.bss) - KERNEL_BASE) {
    __bss_start = .;
    KEEP(*(.bss.boot_probes))
    . = ALIGN(4096);
    /* Early boot tables (TTBR0 identity, TTBR1 blocks, the empty TTBR0 page): written by boot.S with the MMU off. */
    __boot_pgtbl_start = .;
    KEEP(*(.bss.boot_pgtbl))
    __boot_pgtbl_end = .;
    __pgtbl_start = .;
    KEEP(*(.bss.pgtbl))
    __pgtbl_end = .;
    *(.bss .bss.* COMMON)
    . = ALIGN(16);
    __bss_end = .;
  } :data
  /* Kernel stack (SP_EL0) with an unmapped guard page below it. */
  .stack (NOLOAD) : AT(ADDR(.stack) - KERNEL_BASE) ALIGN(4096) {
    __stack_guard = .;
    . += 4096;
    __stack_bottom = .;
    . += 65536;
    __stack_top = .;
  } :data
  /* Exception stack (SP_EL1) with its own guard, then a small emergency stack for nested faults. */
  .exc_stack (NOLOAD) : AT(ADDR(.exc_stack) - KERNEL_BASE) ALIGN(4096) {
    __exc_guard = .;
    . += 4096;
    __exc_bottom = .;
    . += 16384;
    __exc_top = .;
    __emerg_bottom = .;
    . += 4096;
    __emerg_top = .;
  } :data
  __image_end = .;
  /DISCARD/ : { *(.eh_frame .eh_frame_hdr .comment .note.*) }
  ASSERT(_start == 0x40080000, "entry must be at the image base")
  ASSERT((__boot_end - __boot_start) <= 4096, "the boot page (code, literals, switch routine) must fit in one page")
  ASSERT((__vectors & 2047) == 0, "vectors must be aligned to 2048")
  ASSERT((__bss_start & 15) == 0 && (__bss_end & 15) == 0, "BSS alignment")
  ASSERT((__stack_top & 15) == 0 && (__exc_top & 15) == 0 && (__emerg_top & 15) == 0, "stack alignment")
  ASSERT(__bss_end <= __stack_guard, "BSS overlaps stack")
  ASSERT(__image_end - KERNEL_BASE <= 0x40400000, "image exceeds the 4 MiB image window")
  ASSERT((__text_end & 4095) == 0 && (__rodata_end & 4095) == 0 && (__data_start & 4095) == 0, "permission regions must be page aligned")
  ASSERT((__pgtbl_start & 4095) == 0 && (__pgtbl_end - __pgtbl_start) == 28672, "page tables: seven aligned pages")
  ASSERT((__boot_pgtbl_start & 4095) == 0 && (__boot_pgtbl_end - __boot_pgtbl_start) == 12288, "boot tables: three aligned pages")
  ASSERT((__stack_guard & 4095) == 0 && (__exc_guard & 4095) == 0 && (__image_end & 4095) == 0, "guards and image end must be page aligned")
}
