`default_nettype none
`ifndef STRESS_CHECK_COUNT
`define STRESS_CHECK_COUNT 28'd150_000_000
`endif
module stress_multiclock_top(input wire clk,input wire rst,output wire[3:0]led,output wire[3:0]jc);
 wire fast;BUFG b(.I(clk),.O(fast));logic slow=0;always_ff@(posedge fast)slow<=~slow;
 wire[15:0]s0,s1,s2,e0,e1,e2;
 clock_source#(.SEED(1))u_source0(.clk(fast),.rst(rst),.data_out(s0));cdc_sink u_sink0(.clk(slow),.rst(rst),.data_in(s0),.data_out(e0));
 clock_source#(.SEED(3))u_source1(.clk(slow),.rst(rst),.data_out(s1));cdc_sink u_sink1(.clk(fast),.rst(rst),.data_in(s1),.data_out(e1));
 clock_source#(.SEED(7))u_source2(.clk(fast),.rst(rst),.data_out(s2));cdc_sink u_sink2(.clk(slow),.rst(rst),.data_in(s2),.data_out(e2));
 logic[15:0]prev0,prev1,prev2;logic ch0,ch1,ch2;logic[27:0]count;logic pass,fail,done,running;
 always_ff@(posedge fast)begin if(rst)begin prev0<=0;prev1<=0;prev2<=0;ch0<=0;ch1<=0;ch2<=0;count<=0;pass<=0;fail<=0;done<=0;running<=0;end
 else if(!done)begin running<=1;ch0<=ch0|(e0!=prev0);ch1<=ch1|(e1!=prev1);ch2<=ch2|(e2!=prev2);prev0<=e0;prev1<=e1;prev2<=e2;
  if(count==`STRESS_CHECK_COUNT-1)begin pass<=ch0&ch1&ch2;fail<=!(ch0&ch1&ch2);done<=1;running<=0;end else count<=count+1;end end
 assign led={fail,pass,e1[0],e0[0]};assign jc={running,done,fail,pass};
endmodule
`default_nettype wire
