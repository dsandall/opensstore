`default_nettype none
module ring_node#(parameter int ID=0)((* SHORTSHIFT_GEN_MODULE="1" *)input wire clk,
    input wire[15:0]data_in,output logic[15:0]data_out=(16'h1<<ID));
    logic[15:0]captured=(16'h0101^(16'h1111*ID));
    always_ff@(posedge clk)begin captured<=data_in;data_out<={captured[14:0],captured[15]}^(16'h0101*(ID+1));end
endmodule
`default_nettype wire
