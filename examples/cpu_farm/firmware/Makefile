# cpu_farm firmware — both test images:
#   blink.mem     : farm profile — incrementing counter to the LEDS MMIO address (the
#                   JC-checker protocol, ex-two_otter_split blink.S)
#   test_main.mem : socket profile — the UART/ISA self-test (P<n>/F<n> + DONE over UART,
#                   ex-riscv-coreswap test_main.S)
# Both are portable RV32I through the same MMIO map. Prebuilt .mem files are checked in so
# a build does not require a local riscv toolchain; `make -C firmware <img>.mem` rebuilds.
PREFIX  ?= riscv64-elf-
CC       = $(PREFIX)gcc
OBJCOPY  = $(PREFIX)objcopy
OBJDUMP  = $(PREFIX)objdump
CFLAGS   = -march=rv32i -mabi=ilp32 -nostdlib -nostartfiles -T otter.ld

all: blink.mem test_main.mem

%.elf: %.S otter.ld
	$(CC) $(CFLAGS) -o $@ $<
%.bin: %.elf
	$(OBJCOPY) -O binary $< $@
# Convert binary to Verilog hex format (one 32-bit word per line, little-endian)
%.mem: %.bin bin2mem.py
	python3 bin2mem.py $< $@

disasm-%: %.elf
	$(OBJDUMP) -d -M no-aliases $<

clean:
	rm -f *.elf *.bin

.PHONY: all clean
