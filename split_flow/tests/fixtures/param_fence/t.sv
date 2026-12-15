(* shortshift_gen = 1 *)
module g #(parameter SEED = 1) (input clk, input [3:0] a, output reg [3:0] y);
  always @(posedge clk) y <= a ^ SEED[3:0];
endmodule
module top_one (input clk, input [3:0] a, output [3:0] y);
  g #(.SEED(3)) u0 (.clk(clk), .a(a), .y(y));
endmodule
module top_two (input clk, input [3:0] a, output [3:0] y, output [3:0] z);
  g #(.SEED(3)) u0 (.clk(clk), .a(a), .y(y));
  g             u1 (.clk(clk), .a(a), .y(z));
endmodule
