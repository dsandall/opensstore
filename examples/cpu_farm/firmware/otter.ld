/* Linker script for the Otter MCU
   RAM: 16KB at address 0x0000_0000
   No separate ROM — everything lives in BRAM initialized from .mem file */

MEMORY {
    RAM (rwx) : ORIGIN = 0x00000000, LENGTH = 16K
}

SECTIONS {
    .text : {
        *(.text*)
    } > RAM

    .rodata : {
        *(.rodata*)
    } > RAM

    .data : {
        *(.data*)
    } > RAM

    .bss : {
        *(.bss*)
    } > RAM
}
