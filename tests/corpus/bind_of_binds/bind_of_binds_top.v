`default_nettype none
//
// bind_of_binds_top — probe: hierarchical bind (bind-of-binds).
//
// u_super is NOT built from RTL by the split flow: its obit is packaged from the
// two_gen_pipeline BIND RESULT (pack_bind_obit.py) — a whole bound design (genA +
// genB + inner checker) frozen as one super-gen. u_genC is an ordinary tiny fresh
// gen. The outer bind links {super.obit, genC.obit} + this top in one nextpnr pass.
//
// jc passes the inner verdict straight through, so the outer bitstream keeps the
// two_gen_pipeline mega-tester semantics (test.py is a copy). led folds in genC so
// the fresh gen is consumed by real outer logic (relay register = outer checker FFs).
//
module bind_of_binds_top (
    input  wire       clk,
    input  wire       rst,
    output wire [3:0] led,
    output wire [3:0] jc
);
    wire bufg;
    BUFG bufgctrl (
        .I(clk),
        .O(bufg)
    );

    wire [3:0] s_led;   // inner design's led (launch of the super-gen)
    wire [3:0] s_jc;    // inner design's verdict {running, done, fail, pass}
    wire [3:0] c_bus;   // fresh gen's counter

    (* SHORTSHIFT_GEN = "super" *)
    two_gen_super u_super (
        .clk(bufg),
        .rst(rst),
        .led(s_led),
        .jc (s_jc)
    );

    (* SHORTSHIFT_GEN = "genC" *)
    genC u_genC (
        .clk  (bufg),
        .c_bus(c_bus)
    );

    // Outer checker: a relay register on the fresh gen (real outer FFs + LUTs that
    // consume BOTH gens), then fold it into the human-visible leds only.
    reg [3:0] c_relay;
    always @(posedge bufg) begin
        if (rst)
            c_relay <= 4'h0;
        else
            c_relay <= c_bus;
    end

    assign led = s_led ^ c_relay;
    assign jc  = s_jc;
endmodule

`default_nettype wire
