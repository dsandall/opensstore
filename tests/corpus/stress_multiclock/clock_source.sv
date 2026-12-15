`default_nettype none
module clock_source#(parameter int SEED=1)((* SHORTSHIFT_GEN_MODULE="1" *)input wire clk,
 input wire rst,output logic[15:0]data_out);
 always_ff@(posedge clk)if(rst)data_out<=SEED;
 else data_out<={data_out[14:0],data_out[15]^data_out[13]^data_out[12]^data_out[10]};
endmodule
`default_nettype wire
