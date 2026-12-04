/* ivlib ABI 1: a self-contained position-independent code page and offline
   symbol metadata. Dependencies, relocations and writable state require a
   future profile. Group constant data with code so PC-relative accesses work. */
PHDRS {
  code PT_LOAD FLAGS(5);
  metadata PT_NULL FLAGS(4);
}
SECTIONS {
  . = 0x1000;
  .text : { *(.text .text.*) *(.rodata .rodata.*) } :code
  . = ALIGN(4096);
  .dynsym : { *(.dynsym) } :metadata
  .dynstr : { *(.dynstr) } :metadata
  .gnu.hash : { *(.gnu.hash) } :metadata
  .hash : { *(.hash) } :metadata
  .gnu.version : { *(.gnu.version) } :metadata
  .gnu.version_d : { *(.gnu.version_d) } :metadata
  .dynamic : { *(.dynamic) } :metadata
  .forbidden : { *(.data .data.* .bss .bss.* .got .got.* .plt .plt.* .tdata* .tbss* .init_array* .fini_array*) } :metadata
  /DISCARD/ : { *(.eh_frame* .comment .note.*) }
  ASSERT(SIZEOF(.text) > 0 && SIZEOF(.text) <= 4096, "ivlib v1 code and constants must fit one page")
  ASSERT(SIZEOF(.dynsym) <= 24 * 33, "ivlib v1 supports at most 32 exported functions")
  ASSERT(SIZEOF(.forbidden) == 0, "ivlib v1 cannot contain writable state, dynamic references or initializers")
}
