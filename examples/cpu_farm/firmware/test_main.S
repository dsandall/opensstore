# test_main.S — RISC-V ISA verification firmware for the Otter MCU
# Outputs ASCII test results via UART TX at MMIO address 0x11200000
# Protocol: "P<NN>\n" = pass, "F<NN>\n" = fail, "DONE\n" = complete
#
# Tests cover: ALU ops, immediates, memory load/store, branches, jumps

.equ UART_TX_DATA, 0x11200000
.equ UART_TX_BUSY, 0x11200004
.equ LEDS_AD,      0x11080000

.section .text
.globl _start

_start:
    # Set up stack pointer at top of RAM (16KB = 0x4000)
    lui   sp, 0x4            # sp = 0x4000
    addi  sp, sp, -16        # leave some headroom

    # Startup delay: wait ~10ms for programmer echo to finish
    # 50MHz clock, ~7 cycles/iteration → 10ms = 50000000*0.01/7 ≈ 71429 iterations
    lui   t0, %hi(71429)
    addi  t0, t0, %lo(71429)
.Ldelay:
    addi  t0, t0, -1
    bnez  t0, .Ldelay

    # Load MMIO base addresses into saved registers
    lui   s0, %hi(UART_TX_DATA)
    addi  s0, s0, %lo(UART_TX_DATA)   # s0 = 0x11200000 (UART TX data)
    lui   s1, %hi(UART_TX_BUSY)
    addi  s1, s1, %lo(UART_TX_BUSY)   # s1 = 0x11200004 (UART TX busy)
    lui   s2, %hi(LEDS_AD)
    addi  s2, s2, %lo(LEDS_AD)        # s2 = 0x11080000 (LEDs)

    li    s3, 0              # s3 = test counter

    # ===== TEST 01: ADDI =====
    addi  s3, s3, 1          # test_num = 1
    li    t0, 100
    addi  t1, t0, 42
    li    t2, 142
    beq   t1, t2, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 02: ADD =====
    addi  s3, s3, 1
    li    t0, 200
    li    t1, 55
    add   t2, t0, t1
    li    t3, 255
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 03: SUB =====
    addi  s3, s3, 1
    li    t0, 300
    li    t1, 123
    sub   t2, t0, t1
    li    t3, 177
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 04: AND =====
    addi  s3, s3, 1
    li    t0, 0xFF0
    li    t1, 0x0FF
    and   t2, t0, t1
    li    t3, 0x0F0
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 05: OR =====
    addi  s3, s3, 1
    li    t0, 0xFF0
    li    t1, 0x0FF
    or    t2, t0, t1
    li    t3, 0xFFF
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 06: XOR =====
    addi  s3, s3, 1
    li    t0, 0xFF0
    li    t1, 0x0FF
    xor   t2, t0, t1
    li    t3, 0xF0F
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 07: SLL (shift left logical) =====
    addi  s3, s3, 1
    li    t0, 1
    li    t1, 8
    sll   t2, t0, t1
    li    t3, 256
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 08: SRL (shift right logical) =====
    addi  s3, s3, 1
    li    t0, 256
    li    t1, 4
    srl   t2, t0, t1
    li    t3, 16
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 09: SRA (shift right arithmetic) =====
    addi  s3, s3, 1
    li    t0, -128           # 0xFFFFFF80
    li    t1, 4
    sra   t2, t0, t1
    li    t3, -8             # 0xFFFFFFF8
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 10: SLT (set less than, signed) =====
    addi  s3, s3, 1
    li    t0, -5
    li    t1, 3
    slt   t2, t0, t1         # -5 < 3 → t2 = 1
    li    t3, 1
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 11: SLTU (set less than, unsigned) =====
    addi  s3, s3, 1
    li    t0, 3
    li    t1, -5              # large unsigned
    sltu  t2, t0, t1          # 3 < 0xFFFFFFFB → t2 = 1
    li    t3, 1
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 12: LUI =====
    addi  s3, s3, 1
    lui   t0, 0xDEADB
    srli  t1, t0, 12
    li    t2, 0xDEADB
    beq   t1, t2, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 13: SW/LW (store word / load word) =====
    addi  s3, s3, 1
    li    t0, 0x12345678
    la    t1, _test_data
    sw    t0, 0(t1)
    lw    t2, 0(t1)
    beq   t0, t2, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 14: SB/LB (store byte / load byte, signed) =====
    addi  s3, s3, 1
    li    t0, 0xA5
    la    t1, _test_data
    sb    t0, 0(t1)
    lb    t2, 0(t1)           # should sign-extend: 0xFFFFFF A5
    li    t3, -91             # 0xFFFFFFA5
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 15: LBU (load byte unsigned) =====
    addi  s3, s3, 1
    li    t0, 0xA5
    la    t1, _test_data
    sb    t0, 0(t1)
    lbu   t2, 0(t1)           # should NOT sign-extend: 0x000000A5
    li    t3, 0xA5
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 16: SH/LH (store halfword / load halfword) =====
    addi  s3, s3, 1
    li    t0, 0xBEEF
    la    t1, _test_data
    sh    t0, 0(t1)
    lh    t2, 0(t1)           # sign-extend: 0xFFFFBEEF
    li    t3, -16657          # 0xFFFFBEEF
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 17: LHU (load halfword unsigned) =====
    addi  s3, s3, 1
    li    t0, 0xBEEF
    la    t1, _test_data
    sh    t0, 0(t1)
    lhu   t2, 0(t1)           # no sign-extend: 0x0000BEEF
    li    t3, 0xBEEF
    beq   t2, t3, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 18: BEQ (taken) =====
    addi  s3, s3, 1
    li    t0, 42
    li    t1, 42
    beq   t0, t1, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 19: BNE (taken) =====
    addi  s3, s3, 1
    li    t0, 42
    li    t1, 43
    bne   t0, t1, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 20: BLT (taken, signed) =====
    addi  s3, s3, 1
    li    t0, -10
    li    t1, 5
    blt   t0, t1, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 21: BGE (taken, signed) =====
    addi  s3, s3, 1
    li    t0, 5
    li    t1, -10
    bge   t0, t1, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 22: BLTU (taken, unsigned) =====
    addi  s3, s3, 1
    li    t0, 5
    li    t1, -1              # large unsigned
    bltu  t0, t1, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 23: BGEU (taken, unsigned) =====
    addi  s3, s3, 1
    li    t0, -1              # large unsigned
    li    t1, 5
    bgeu  t0, t1, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 24: JAL (jump and link) =====
    addi  s3, s3, 1
    jal   t0, .Ljal_target
.Ljal_ret:
    jal   ra, test_fail
    j     .Ljal_done
.Ljal_target:
    # t0 should hold return address (.Ljal_ret)
    la    t1, .Ljal_ret
    beq   t0, t1, 1f
    jal   ra, test_fail
    j     .Ljal_done
1:  jal   ra, test_pass
.Ljal_done:

    # ===== TEST 25: JALR (jump and link register) =====
    addi  s3, s3, 1
    la    t0, .Ljalr_target
    jalr  t1, t0, 0
.Ljalr_ret:
    jal   ra, test_fail
    j     .Ljalr_done
.Ljalr_target:
    la    t2, .Ljalr_ret
    beq   t1, t2, 1f
    jal   ra, test_fail
    j     .Ljalr_done
1:  jal   ra, test_pass
.Ljalr_done:

    # ===== TEST 26: AUIPC =====
    addi  s3, s3, 1
.Lauipc_here:
    auipc t0, 0               # t0 = PC of this instruction
    la    t1, .Lauipc_here
    beq   t0, t1, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 27: SLLI (shift left immediate) =====
    addi  s3, s3, 1
    li    t0, 3
    slli  t1, t0, 4           # 3 << 4 = 48
    li    t2, 48
    beq   t1, t2, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 28: ANDI =====
    addi  s3, s3, 1
    li    t0, 0xFF
    andi  t1, t0, 0x0F
    li    t2, 0x0F
    beq   t1, t2, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 29: ORI =====
    addi  s3, s3, 1
    li    t0, 0xF0
    ori   t1, t0, 0x0F
    li    t2, 0xFF
    beq   t1, t2, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== TEST 30: XORI =====
    addi  s3, s3, 1
    li    t0, 0xFF
    xori  t1, t0, 0x0F
    li    t2, 0xF0
    beq   t1, t2, 1f
    jal   ra, test_fail
    j     2f
1:  jal   ra, test_pass
2:

    # ===== ALL DONE =====
    # Show test count on LEDs
    sw    s3, 0(s2)

    # Print "DONE\n"
    li    a0, 'D'
    jal   ra, uart_putc
    li    a0, 'O'
    jal   ra, uart_putc
    li    a0, 'N'
    jal   ra, uart_putc
    li    a0, 'E'
    jal   ra, uart_putc
    li    a0, '\n'
    jal   ra, uart_putc

    # Halt: infinite loop
.Lhalt:
    j     .Lhalt


# ============================================================================
# Subroutines
# ============================================================================

# uart_putc: send byte in a0 via UART TX
# Clobbers: t6
uart_putc:
    lw    t6, 0(s1)           # read UART_TX_BUSY
    bnez  t6, uart_putc       # spin while busy
    sw    a0, 0(s0)           # write byte to UART_TX_DATA
    ret

# test_pass: print "P<NN>\n" where NN is the test number in s3
# Clobbers: a0, t4, t5
test_pass:
    addi  sp, sp, -4
    sw    ra, 0(sp)
    li    a0, 'P'
    jal   ra, uart_putc
    j     print_test_num

# test_fail: print "F<NN>\n" where NN is the test number in s3
# Clobbers: a0, t4, t5
test_fail:
    addi  sp, sp, -4
    sw    ra, 0(sp)
    li    a0, 'F'
    jal   ra, uart_putc
    j     print_test_num

# print_test_num: print 2-digit decimal test number from s3, then '\n'
print_test_num:
    # tens digit
    mv    t4, s3
    li    t5, 10
    # integer divide by 10: subtract in a loop
    li    a0, '0'
.Ldiv10:
    blt   t4, t5, .Ldiv10_done
    sub   t4, t4, t5
    addi  a0, a0, 1
    j     .Ldiv10
.Ldiv10_done:
    jal   ra, uart_putc
    # ones digit
    addi  a0, t4, '0'
    jal   ra, uart_putc
    # newline
    li    a0, '\n'
    jal   ra, uart_putc
    # return
    lw    ra, 0(sp)
    addi  sp, sp, 4
    ret

.section .data
.align 4
_test_data:
    .word 0
    .word 0
    .word 0
    .word 0
