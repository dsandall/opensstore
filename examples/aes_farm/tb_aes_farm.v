`timescale 1ns/1ps
`default_nettype none
module BUFG(input wire I, output wire O); assign O = I; endmodule
module tb_aes_farm;
    reg clk = 0;
    reg rst = 1;
    wire [3:0] led, jc;
    always #5 clk = ~clk;
    aes_farm_top dut(.clk(clk), .rst(rst), .led(led), .jc(jc));
    initial begin
        repeat (4) @(posedge clk);
        rst <= 0;
        repeat (500) begin
            @(posedge clk);
            if (jc[2]) begin
                if (jc[0] && !jc[1]) $display("SIM_PASS");
                else $display("SIM_FAIL");
                $finish;
            end
        end
        $display("SIM_TIMEOUT");
        $finish;
    end
endmodule
`default_nettype wire
