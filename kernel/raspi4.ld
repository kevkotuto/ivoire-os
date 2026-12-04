ENTRY(_start)

PHDRS {
  text PT_LOAD FLAGS(5);
  rodata PT_LOAD FLAGS(4);
  data PT_LOAD FLAGS(6);
}

SECTIONS {
  . = 0x80000;
  __raspi4_image_start = .;
  .text : {
    KEEP(*(.text.boot))
    *(.text .text.*)
  } :text
  .rodata : ALIGN(16) { *(.rodata .rodata.*) } :rodata
  .data : ALIGN(16) { *(.data .data.*) } :data
  .bss (NOLOAD) : ALIGN(16) {
    __raspi4_bss_start = .;
    *(.bss .bss.* COMMON)
    . = ALIGN(16);
    __raspi4_bss_end = .;
  } :data
  .stack (NOLOAD) : ALIGN(16) {
    . += 64K;
    __raspi4_stack_top = .;
  } :data
  __raspi4_image_end = .;
  __raspi4_image_size = __raspi4_image_end - __raspi4_image_start;

  /DISCARD/ : { *(.eh_frame .eh_frame_hdr .comment .note.*) }

  ASSERT(_start == 0x80000, "Pi 4 entry must be the first byte of kernel8.img")
  ASSERT((__raspi4_bss_start & 15) == 0 && (__raspi4_bss_end & 15) == 0, "Pi 4 BSS alignment")
  ASSERT((__raspi4_stack_top & 15) == 0, "Pi 4 stack alignment")
}
