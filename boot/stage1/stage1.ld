ENTRY(_mbr_start)

SECTIONS
{
    . = 0x7C00;
    .boot : { KEEP(*(.boot)) }
    /DISCARD/ : { *(.eh_frame*) *(.comment) *(.note*) *(.gcc_except_table*) }
}
