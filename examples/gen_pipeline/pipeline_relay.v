`default_nettype none
module pipeline_relay(
    (* SHORTSHIFT_GEN_MODULE = "1" *) input wire clk,
    input wire [7:0] data_in,
    input wire gate_in,
    output reg [7:0] data_out,
    output reg gate_out
);
    reg [7:0] captured;
    reg gate_q;
    always @(posedge clk) begin
        captured <= data_in;
        data_out <= captured;
        gate_q <= gate_in;
        gate_out <= gate_q;
    end
endmodule
`default_nettype wire
