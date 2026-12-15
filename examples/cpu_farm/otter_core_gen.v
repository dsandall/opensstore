`default_nettype none
// otter_core_gen — the swappable-core GEN: OTTER_MCU (CPU + 8-BRAM memory (MEM_ADDR_WIDTH=13 = 8192 words = 32KB; empirically the min that RUNS on silicon - width<=12 boots+1-store-then-hangs; holds the 11-word blink firmware) + DSP),
// unused/flow-controlled inputs tied off inside, exposing a LAUNCH-ONLY boundary of
// only *live* wires: the decoded MMIO LED write {led_data, led_we}. Exposing the raw
// 32-bit IOBUS fails the boundary registration because its constant bits (fixed
// address high bits) have no backing FDRE; decoding the write here keeps every
// boundary bit a real toggling signal the CPU drives. Both Otter and Hazard3 gens
// present this same {clk, rst, led_data[15:0], led_we} face -> interchangeable.
//
// Firmware is write-only and baked into BRAM, so tying IOBUS_IN/INTR/PROG_RX off is
// functionally complete for the liveness test.
module otter_core_gen (
    (* SHORTSHIFT_GEN_MODULE = "1" *) input  wire        clk,
    input  wire        rst,
    output reg  [15:0] led_data,   // MMIO write data (the firmware's counter)
    output reg         led_we      // 1-cycle strobe: a write to LEDS_AD
);
    localparam [31:0] LEDS_AD = 32'h11080000;

    wire [31:0] iobus_out, iobus_addr;
    wire        iobus_wr;
    OTTER_MCU #(.MEM_ADDR_WIDTH(13)) u_mcu (
        .CLK       (clk),
        .EXT_RESET (rst),
        .INTR      (1'b0),
        .IOBUS_IN  (32'b0),
        .IOBUS_OUT (iobus_out),
        .IOBUS_ADDR(iobus_addr),
        .IOBUS_WR  (iobus_wr),
        .PROG_RX   (1'b1),
        .PROG_TX   ()
    );

    // Register the launch boundary inside the gen (the split-flow boundary_map
    // locks each launch bit's backing FDRE; a combinational output has none).
    always @(posedge clk) begin
        if (rst) begin
            led_data <= 16'd0;
            led_we   <= 1'b0;
        end else begin
            led_data <= iobus_out[15:0];
            led_we   <= iobus_wr && (iobus_addr == LEDS_AD);
        end
    end
endmodule
`default_nettype wire
