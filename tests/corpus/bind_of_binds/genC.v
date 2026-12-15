`default_nettype none
//
// genC — the tiny fresh LUT gen bound BESIDE the frozen super-gen.
// Same shape as two_gen_pipeline's genA: LFSR divider (no carry chain — carry chains
// clash with the gen legaliser) advancing a 4-bit counter launched over the boundary.
//
module genC (
    (* SHORTSHIFT_GEN_MODULE = "1" *) input  wire clk,
    output reg [3:0] c_bus
);
    reg  [3:0]  producer;
    reg  [21:0] lfsr;
    wire        lfsr_fb = lfsr[21] ^ lfsr[20];   // x^22 + x^21 + 1 (maximal length)

    always @(posedge clk) begin
        lfsr <= (lfsr == 22'b0) ? 22'h1 : {lfsr[20:0], lfsr_fb};
        if (lfsr == 22'h1)
            producer <= producer + 4'h1;
        c_bus <= producer;
    end
endmodule

`default_nettype wire
