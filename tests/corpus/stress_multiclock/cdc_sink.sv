`default_nettype none
module cdc_sink((* SHORTSHIFT_GEN_MODULE="1" *)input wire clk,input wire rst,
 input wire[15:0]data_in,output logic[15:0]data_out);
 logic[15:0]sync1,sync2;
 always_ff@(posedge clk)if(rst)begin sync1<=0;sync2<=0;data_out<=0;end
 else begin sync1<=data_in;sync2<=sync1;data_out<=sync2;end
endmodule
`default_nettype wire
