`timescale 1ns/1ps
module BUFG(input wire I,output wire O);assign O=I;endmodule
module tb;reg clk=0,rst=1;wire[3:0]led,jc;always#5 clk=~clk;stress_multi_edge_top d(clk,rst,led,jc);initial begin repeat(4)@(posedge clk);rst<=0;wait(jc[2]);if(jc[0]&&!jc[1])$display("SIM_PASS");else $display("SIM_FAIL");$finish;end endmodule
