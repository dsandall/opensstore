`default_nettype none
module fanout_source((* SHORTSHIFT_GEN_MODULE="1" *) input wire clk, output logic [63:0] data_out);
    logic [63:0] lfsr = 64'h1;
    always_ff @(posedge clk) begin
        lfsr <= {lfsr[62:0], lfsr[63]^lfsr[62]^lfsr[60]^lfsr[59]};
        data_out <= lfsr;
    end
endmodule
`default_nettype wire
