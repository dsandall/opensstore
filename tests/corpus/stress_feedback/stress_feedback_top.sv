`default_nettype none
`ifndef STRESS_CHECK_COUNT
`define STRESS_CHECK_COUNT 28'd150_000_000
`endif
module stress_feedback_top(input wire clk,input wire rst,output wire[3:0]led,output wire[3:0]jc);
 localparam int N=8;wire bufg;BUFG b(.I(clk),.O(bufg));wire[15:0]link[N];
 genvar g;generate for(g=0;g<N;g++)begin:nodes ring_node#(.ID(g))u_node(.clk(bufg),.data_in(link[(g+N-1)%N]),.data_out(link[g]));end endgenerate
 logic[15:0]prev[N];logic changed[N];logic[27:0]count;logic[4:0]warmup;logic pass,fail,done,running,all_ok;
 always_ff@(posedge bufg)begin
  if(rst)begin count<=0;warmup<=0;pass<=0;fail<=0;done<=0;running<=0;for(int i=0;i<N;i++)begin prev[i]<=0;changed[i]<=0;end end
  else if(!done)begin running<=1;for(int i=0;i<N;i++)begin changed[i]<=changed[i]|(link[i]!=prev[i]);prev[i]<=link[i];end
   if(warmup<20)warmup<=warmup+1;else if(count==`STRESS_CHECK_COUNT-1)begin all_ok=1;for(int i=0;i<N;i++)all_ok&=changed[i];pass<=all_ok;fail<=!all_ok;done<=1;running<=0;end else count<=count+1;
  end
 end
 assign led={fail,pass,link[1][0],link[0][0]};assign jc={running,done,fail,pass};
endmodule
`default_nettype wire
