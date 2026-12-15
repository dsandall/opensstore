// AXI-Stream checker: receives bytes 0..255 and verifies they arrive in order.
// Deliberately toggles tready every cycle to exercise backpressure on the generator.
// Asserts pass HIGH after all 256 bytes match; latches fail HIGH on any mismatch.

module axi_stream_check (
    input  wire       clk,
    input  wire       rst,        // synchronous, active-high
    input  wire [7:0] tdata,
    input  wire       tvalid,
    output reg        tready,
    input  wire       tlast,
    output reg        pass,
    output reg        fail
);

    reg [7:0] expected;     // next byte we should see
    reg       rdy_toggle;   // used to alternate tready each cycle

    always @(posedge clk) begin
        if (rst) begin
            expected   <= 8'd0;
            rdy_toggle <= 1'b0;
            tready     <= 1'b0;
            pass       <= 1'b0;
            fail       <= 1'b0;
        end else if (!pass && !fail) begin
            // Alternate tready every cycle: 0,1,0,1,...
            // Generator must hold tdata stable when tready is low.
            rdy_toggle <= ~rdy_toggle;
            tready     <= ~rdy_toggle;   // will be 1 when rdy_toggle was 0

            if (tvalid && tready) begin
                if (tdata != expected) begin
                    // Wrong byte received — latch failure and stop accepting
                    fail   <= 1'b1;
                    tready <= 1'b0;
                end else if (tlast) begin
                    // Correct final byte — all 256 bytes matched
                    pass   <= 1'b1;
                    tready <= 1'b0;
                end else begin
                    expected <= expected + 8'd1;
                end
            end
        end else begin
            // Done; stop accepting
            tready <= 1'b0;
        end
    end

endmodule
