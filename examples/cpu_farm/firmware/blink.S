# blink.S — coreswap CPU-gen liveness firmware.
#
# Write-ONLY (no MMIO reads), so it's insensitive to the split-flow boundary's
# read latency (the registered IOBUS adds +1/+2 cycles; a write-only protocol
# tolerates the uniform delay — see docs). Increments a counter and writes it to
# LEDS each iteration; the rest's checker verifies the increment on IOBUS. Just
# running exercises the CPU + the 16-BRAM instruction memory; the store exercises
# the data path. (Functional ISA correctness is already covered by the monolithic
# test_main UART suite; this only needs to prove the BOUND core executes.)

.equ LEDS_AD, 0x11080000

.section .text
.globl _start
_start:
    lui   sp, 0x4               # stack near top of 16KB RAM
    addi  sp, sp, -16
    lui   s2, %hi(LEDS_AD)
    addi  s2, s2, %lo(LEDS_AD)  # s2 = LEDS MMIO address
    li    s3, 0                 # s3 = counter

loop:
    sw    s3, 0(s2)            # LEDS = counter  (boundary write, monotonic)
    addi  s3, s3, 1
    # delay so the checker comfortably samples each value (~slow on a ~50 MHz core)
    lui   t0, 0x4              # ~262k iterations
1:  addi  t0, t0, -1
    bnez  t0, 1b
    j     loop
