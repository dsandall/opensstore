`default_nettype none
module mesh_node#(parameter int ID=0)(
 (* SHORTSHIFT_GEN_MODULE="1" *)input wire clk,
 input wire[7:0]north_in,east_in,south_in,west_in,
 output logic[7:0]north_out=8'h11+ID,east_out=8'h31+ID,south_out=8'h51+ID,west_out=8'h71+ID);
 logic[7:0]n,e,s,w;
 always_ff@(posedge clk)begin
  n<=north_in;e<=east_in;s<=south_in;w<=west_in;
  north_out<={s[6:0],s[7]}^(8'h03+ID);east_out<={w[5:0],w[7:6]}^(8'h05+ID);
  south_out<={n[4:0],n[7:5]}^(8'h09+ID);west_out<={e[3:0],e[7:4]}^(8'h11+ID);
 end
endmodule
`default_nettype wire
