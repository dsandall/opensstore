`default_nettype none
//
// two_gen_super — FRONTEND-ELABORATION STUB (bind-of-binds probe).
//
// The split flow's frontend (module_gen_frontend.py) elaborates the whole design with
// yosys to validate partition ports, so the super-gen module needs *a* definition with
// the right port list. The silicon NEVER comes from this file: the super partition's
// obit is packaged from the two_gen_pipeline BIND RESULT by pack_bind_obit.py and
// placed at build/opensstore-super/super.obit by the Makefile — the outer bind consumes
// only that. (Building this stub through the gen flow would produce a different,
// meaningless gen; don't.)
//
module two_gen_super (
    (* SHORTSHIFT_GEN_MODULE = "1" *) input wire clk,
    input  wire       rst,
    output reg  [3:0] led,
    output reg  [3:0] jc
);
    always @(posedge clk) begin
        if (rst) begin
            led <= 4'h0;
            jc  <= 4'h0;
        end else begin
            led <= led + 4'h1;
            jc  <= led;
        end
    end
endmodule

`default_nettype wire
