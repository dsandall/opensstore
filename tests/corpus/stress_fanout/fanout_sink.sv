`default_nettype none
module fanout_sink((* SHORTSHIFT_GEN_MODULE="1" *) input wire clk, input wire [63:0] data_in,
                   output logic [7:0] echo);
    logic [63:0] captured;
    always_ff @(posedge clk) begin
        captured <= data_in;
        echo <= captured[7:0]^captured[15:8]^captured[23:16]^captured[31:24]
              ^captured[39:32]^captured[47:40]^captured[55:48]^captured[63:56];
    end
endmodule
`default_nettype wire
