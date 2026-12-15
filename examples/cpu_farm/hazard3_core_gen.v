`default_nettype none
// hazard3_core_gen — the farm's Hazard3 flavor of the swappable-core GEN. Instantiates riscv-coreswap's HAZARD3_MCU (drop-in
// MMIO twin of OTTER_MCU) directly — NOT via coreswap's cpu_core_gen — for two reasons:
//   1. memory footprint: cpu_core_gen leaves MEM_WORDS_LOG2 at its default 14 (64KB =
//      16 RAMB36), which cannot fit the four_otter floorplan regions the farm reuses
//      (BRAM legalise failure). 13 (32KB = 8 RAMB36) matches the otter gen's footprint.
//   2. boundary face: the farm face has no uart tx, and the blink firmware never touches
//      the UART, so the in-gen uart_tx + IOBUS read path are dropped (reads tied to 0),
//      mirroring otter_core_gen's tie-off philosophy (launch-only boundary).
//
// Firmware: HAZARD3_MCU $readmemh's hazard3_memory.mem — the farm Makefile fills it with
// the blink counter firmware (portable RV32I, same LEDS_AD MMIO write sequence the farm's
// otter_checker verifies), NOT coreswap's test_main (which writes LEDs only once at the
// end and can never satisfy the checker's incrementing-sequence protocol).
module hazard3_core_gen (
    (* SHORTSHIFT_GEN_MODULE = "1" *) input  wire        clk,
    input  wire        rst,
    output reg  [15:0] led_data,   // MMIO write data (the firmware's counter)
    output reg         led_we      // 1-cycle strobe: a write to LEDS_AD
);
    localparam [31:0] LEDS_AD = 32'h11080000;

    wire [31:0] iobus_out, iobus_addr;
    wire        iobus_wr;

    HAZARD3_MCU #(.MEM_WORDS_LOG2(13)) mcu (
        .CLK(clk), .EXT_RESET(rst), .INTR(1'b0),
        .IOBUS_IN(32'b0), .IOBUS_OUT(iobus_out),
        .IOBUS_ADDR(iobus_addr), .IOBUS_WR(iobus_wr),
        .PROG_RX(1'b1), .PROG_TX()
    );

    // Registered launch boundary (clean, all-live).
    always @(posedge clk) begin
        if (rst) begin
            led_we   <= 1'b0;
            led_data <= 16'b0;
        end else begin
            led_we   <= iobus_wr && (iobus_addr == LEDS_AD);
            led_data <= iobus_out[15:0];
        end
    end
endmodule
