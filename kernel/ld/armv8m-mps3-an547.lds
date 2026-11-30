/*
 * Linker script for Arm MPS3 AN547 (Cortex-M55, Corstone-300).
 *
 * - The vector table is placed at the beginning of ITCM (0x0000_0000),
 *   from which the core fetches the initial MSP and the reset vector.
 *   The reset handler sets VTOR to this table.
 * - The kernel is placed in DDR, in the range that the IDAU attributes to
 *   Non-secure (0x6000_0000 - 0x6FFF_FFFF), to ease the future migration to
 *   the Non-secure state (see plan/cortex_m55.md §3.6). While the core runs
 *   in the Secure state with the SAU disabled, every address is Secure.
 * - The heap starts at __heap_start and extends to the end of the
 *   executable region of DDR (0x9FFF_FFFF).
 */
OUTPUT_ARCH(arm)
ENTRY(reset_handler)

MEMORY
{
    ITCM (rx)  : ORIGIN = 0x00000000, LENGTH = 512K
    DDR  (rwx) : ORIGIN = 0x60000000, LENGTH = 1024M
}

/* Stack of exception handlers (MSP). */
__msp_stack_size = 64K;

/* Stack of the first thread (PSP), which runs `kernel_main()` and then `run_main()`. */
__boot_stack_size = 2M;

SECTIONS
{
    .vectors : ALIGN(2048)
    {
        __vectors_start = .;
        KEEP(*(.vectors))
        __vectors_end = .;
    } > ITCM

    .text : ALIGN(4)
    {
        __executable_start = .;
        *(.text.reset_handler)
        *(.text .text.*)
        __etext = .;
    } > DDR

    /* Debug symbols for stack tracing (not used on Armv8-M yet). */
    __debug_abbrev_start = .;
    __debug_abbrev_size = 0;
    __debug_info_start = .;
    __debug_info_size = 0;
    __debug_aranges_start = .;
    __debug_aranges_size = 0;
    __debug_ranges_start = .;
    __debug_ranges_size = 0;
    __debug_str_start = .;
    __debug_str_size = 0;
    __debug_line_start = .;
    __debug_line_size = 0;

    .rodata : ALIGN(4)
    {
        *(.rodata .rodata.*)
    } > DDR

    /* Unwind tables of ARM EHABI, used by `ehabi_unwind` (unused with `-C panic=abort`). */
    .ARM.extab : { *(.ARM.extab* .gnu.linkonce.armextab.*) } > DDR
    .ARM.exidx : {
        __exidx_start = .;
        *(.ARM.exidx* .gnu.linkonce.armexidx.*)
        __exidx_end = .;
    } > DDR

    .data : ALIGN(8)
    {
        __data_start = .;
        *(.data .data.*)
        __data_end = .;
    } > DDR

    .bss (NOLOAD) : ALIGN(8)
    {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(8);
        __bss_end = .;
    } > DDR

    /* Stacks are not cleared by the reset handler. */
    .stack (NOLOAD) : ALIGN(8)
    {
        __msp_stack_bottom = .;
        . += __msp_stack_size;
        __msp_stack_top = .;

        __boot_stack_bottom = .;
        . += __boot_stack_size;
        __boot_stack_top = .;
    } > DDR

    . = ALIGN(4096);
    __heap_start = .;
    __heap_end = ORIGIN(DDR) + LENGTH(DDR);

    /DISCARD/ : { *(.ARM.attributes) }
}
