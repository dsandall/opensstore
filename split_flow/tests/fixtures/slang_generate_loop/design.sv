module generated_core #(
    parameter int INDEX = 0
) (
    input  logic       clk,
    input  logic [3:0] din,
    output logic [3:0] dout
);
    always_ff @(posedge clk)
        dout <= din ^ INDEX[3:0];
endmodule

module generate_loop_top (
    input  logic       clk,
    input  logic [3:0] din,
    output logic [3:0] dout
);
    logic [3:0] stage [0:3];
    assign stage[0] = din;

    genvar i;
    generate
        for (i = 0; i < 3; i = i + 1) begin: cores
            generated_core #(.INDEX(i)) core_instance (
                .clk  (clk),
                .din  (stage[i]),
                .dout (stage[i + 1])
            );
        end
    endgenerate

    assign dout = stage[3];
endmodule
