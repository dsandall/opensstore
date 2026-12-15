`default_nettype none
// tb_seam_drain — behavioral self-check of the W-bit relay corridor.
// Compile with -DSEAM_CHECK_COUNT=28'd4000; prints SIM_PASS / SIM_FAIL.
// The inverting ring needs 2W warm cycles before every lane has toggled, so the
// short on-chip CHECK_COUNT must stay >> 2W (4000 covers W up to ~1000).
`timescale 1ns/1ps
module BUFG (input wire I, output wire O);
    assign O = I;
endmodule

module tb_seam_drain;
    reg clk = 0, rst = 1;
    always #5 clk = ~clk;
    wire [3:0] led, jc;
    seam_drain_top dut (.clk(clk), .rst(rst), .led(led), .jc(jc));
    wire pass = jc[0], fail = jc[1], done = jc[2];
    integer cyc = 0;
    always @(posedge clk) cyc <= cyc + 1;
    initial begin
        repeat (4) @(posedge clk);
        rst <= 0;
        while (!done && cyc < 40000) @(posedge clk);
        $display("RESULT cyc=%0d done=%b pass=%b fail=%b match=%b a_live=%b b_live=%b",
                 cyc, done, pass, fail, dut.match_alive,
                 &(dut.a_saw_hi & dut.a_saw_lo), &(dut.b_saw_hi & dut.b_saw_lo));
        if (done && pass && !fail) $display("SIM_PASS");
        else                       $display("SIM_FAIL");
        $finish;
    end
endmodule
`default_nettype wire
