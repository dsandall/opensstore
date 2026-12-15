`default_nettype none
// cpu_core_gen (Otter variant) — the swappable CPU-core GEN for the SoC swap socket.
//
// Holds the latency-COUPLED subsystem: the RISC-V core + its 16-BRAM memory + the
// UART TX. Keeping the UART inside the gen means the firmware's busy-poll handshake
// (spin on UART_TX_BUSY, then write UART_TX_DATA) is entirely internal — no split
// boundary in the handshake, so the +1/+2 boundary latency can't desync it (the
// reason a UART-in-the-rest split drops bytes).
//
// Only latency-TOLERANT signals cross the boundary, all registered launch outputs:
//   - tx        : the UART serial line (a 1-cycle-delayed bitstream is still valid)
//   - led_we/_data : decoded LED MMIO write (write-only; exposing the raw 32-bit
//                    IOBUS fails boundary registration on its constant address bits)
// The firmware reads only UART_TX_BUSY (internal) and writes UART_TX_DATA (internal)
// + LEDS (out), so there is no capture side. Both Otter and Hazard3 gens present this
// same {clk,rst,tx,led_we,led_data} face -> swap the gen, rebind.
module cpu_core_gen (
    (* SHORTSHIFT_GEN_MODULE = "1" *) input  wire        clk,
    input  wire        rst,
    output reg         tx,            // UART serial out (to the rest's TX pin)
    output reg         led_we,        // decoded LED-write strobe
    output reg  [15:0] led_data       // decoded LED-write data
);
    localparam [31:0] UART_TX_DATA = 32'h11200000;
    localparam [31:0] UART_TX_BUSY = 32'h11200004;
    localparam [31:0] LEDS_AD      = 32'h11080000;

    wire [31:0] iobus_out, iobus_addr;
    wire        iobus_wr;
    reg  [31:0] iobus_in;

    OTTER_MCU mcu (
        .CLK(clk), .EXT_RESET(rst), .INTR(1'b0),
        .IOBUS_IN(iobus_in), .IOBUS_OUT(iobus_out),
        .IOBUS_ADDR(iobus_addr), .IOBUS_WR(iobus_wr),
        .PROG_RX(1'b1), .PROG_TX()
    );

    // UART TX inside the gen (50 MHz core clock / 115200 baud = 434 cyc/bit).
    wire uart_busy, uart_serial;
    uart_tx #(.CLKS_PER_BIT(434)) u_tx (
        .i_Clock  (clk),
        .i_Tx_DV  (iobus_wr && (iobus_addr == UART_TX_DATA)),
        .i_Tx_Byte(iobus_out[7:0]),
        .o_Tx_Active(uart_busy),
        .o_Tx_Serial(uart_serial),
        .o_Tx_Done()
    );

    // IOBUS reads served internally: only UART_TX_BUSY is read by the firmware.
    always @* begin
        iobus_in = 32'b0;
        if (iobus_addr == UART_TX_BUSY) iobus_in[0] = uart_busy;
    end

    // Registered launch boundary (clean, all-live).
    always @(posedge clk) begin
        if (rst) begin
            tx <= 1'b1;           // UART idles high
            led_we <= 1'b0;
            led_data <= 16'b0;
        end else begin
            tx <= uart_serial;
            led_we   <= iobus_wr && (iobus_addr == LEDS_AD);
            led_data <= iobus_out[15:0];
        end
    end
endmodule
`default_nettype wire
