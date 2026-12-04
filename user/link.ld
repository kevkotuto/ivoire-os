/* User programs: static ET_EXEC at 0x400000, one page-aligned segment per permission class (W^X, no page shared). */
ENTRY(_start)
PHDRS {
  text PT_LOAD FLAGS(5);
  rodata PT_LOAD FLAGS(4);
  data PT_LOAD FLAGS(6);
}
SECTIONS {
  . = 0x400000;
  .text : { *(.text._start) *(.text .text.*) } :text
  . = ALIGN(4096);
  .rodata : { *(.rodata .rodata.*) } :rodata
  . = ALIGN(4096);
  .data : { *(.data .data.*) } :data
  .bss : { *(.bss .bss.* COMMON) } :data
  /DISCARD/ : { *(.eh_frame .eh_frame_hdr .comment .note.* .ARM.attributes .gnu.*) }
}
