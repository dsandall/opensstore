`default_nettype none
module pipeline_head(
    (* SHORTSHIFT_GEN_MODULE = "1" *) input wire clk,
    output reg [7:0] data_out,
    output reg gate_out
);
    reg [15:0] lfsr = 16'h1;
    wire feedback = lfsr[15] ^ lfsr[13] ^ lfsr[12] ^ lfsr[10];
    always @(posedge clk) begin
        lfsr <= (lfsr == 0) ? 16'h1 : {lfsr[14:0], feedback};
        data_out <= lfsr[7:0];
        gate_out <= lfsr[15] ^ lfsr[5];
    end
endmodule
`default_nettype wire
