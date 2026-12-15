`default_nettype none
`ifndef STRESS_CHECK_COUNT
`define STRESS_CHECK_COUNT 28'd150_000_000
`endif
module stress_multi_edge_top(input wire clk,input wire rst,output wire[3:0]led,output wire[3:0]jc);
 localparam int N=4;wire bufg;BUFG b(.I(clk),.O(bufg));
 wire[7:0]no[N],eo[N],so[N],wo[N];
 genvar g;generate for(g=0;g<N;g++)begin:nodes
  mesh_node#(.ID(g))u_node(.clk(bufg),.north_in(so[(g+2)%N]),.south_in(no[(g+2)%N]),
   .east_in(wo[g^1]),.west_in(eo[g^1]),.north_out(no[g]),.east_out(eo[g]),.south_out(so[g]),.west_out(wo[g]));
 end endgenerate
 logic[7:0]prev[N];logic changed[N];logic[27:0]count;logic pass,fail,done,running,all_ok;
 always_ff@(posedge bufg)begin if(rst)begin count<=0;pass<=0;fail<=0;done<=0;running<=0;for(int i=0;i<N;i++)begin prev[i]<=0;changed[i]<=0;end end
 else if(!done)begin running<=1;for(int i=0;i<N;i++)begin changed[i]<=changed[i]|(no[i]!=prev[i]);prev[i]<=no[i];end
  if(count==`STRESS_CHECK_COUNT-1)begin all_ok=1;for(int i=0;i<N;i++)all_ok&=changed[i];pass<=all_ok;fail<=!all_ok;done<=1;running<=0;end else count<=count+1;end end
 assign led={fail,pass,no[1][0],no[0][0]};assign jc={running,done,fail,pass};
endmodule
`default_nettype wire
