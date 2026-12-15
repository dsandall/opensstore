// AXI-Stream generator: sends bytes 0..255 in sequence, holds tvalid+tdata
// stable until the receiver asserts tready, asserts tlast on byte 255.
//
// This is normal, Vivado-compilable RTL. The only split-flow markup is the
// opensstore pragmas (SHORTSHIFT_*), which Vivado ignores as unknown attributes:
//   - SHORTSHIFT_GEN_MODULE marks this module as eligible to be a GEN partition.
//   - SHORTSHIFT_PORT="ignore" excludes a port from the cross-partition boundary.
// The module-gen frontend (tools/split_flow/module_gen_frontend.py) reads these
// pragmas and emits the low-level boundary-annotated gen wrapper + rest stub
// that the lower toolchain (boundary_map.py / pre_place_gen.py) has always
// consumed; the
// data/control ports below are classified launch/capture automatically.

`default_nettype none

module axi_stream_gen (
    (* SHORTSHIFT_GEN_MODULE = "1" *)
    input  wire       clk,
    input  wire       rst,                                  // synchronous, active-high
    output reg [7:0]  tdata,                                // launch boundary
    output reg        tvalid,                               // launch boundary
    input  wire       tready,                               // capture boundary
    output reg        tlast,                                // launch boundary
    // not a partition boundary: unconnected at the merged top, so a default
    // launch classification would pin a phantom anchor. Mark it ignore.
    (* SHORTSHIFT_PORT = "ignore" *)
    output reg        done
);

    // tready_q registers the inbound tready exactly once.  The cell-finder
    // identifies this FF by tracing the annotated `tready` port to the FDRE
    // whose D pin captures it (no LUT in the path), so the annotation lives
    // on the port rather than on this reg.
    reg tready_q;

    reg [7:0] count;

    // Single-stage pipeline: tdata IS the boundary FF (driven directly).  The
    // count/tdata pair must advance together on each completed handshake so a
    // toggling tready never causes the same byte to be sampled twice by the
    // checker.  When the handshake hasn't completed, tdata holds (no else
    // assignment in the handshake branch, no implicit re-clock either).
    always @(posedge clk) begin
        tready_q <= tready;
        if (rst) begin
            count  <= 8'd0;
            tdata  <= 8'd0;
            tvalid <= 1'b1;
            tlast  <= 1'b0;
            done   <= 1'b0;
        end else if (!done) begin
            if (tvalid && tready_q) begin
                if (count == 8'd255) begin
                    tvalid <= 1'b0;
                    done   <= 1'b1;
                end else begin
                    count  <= count  + 8'd1;
                    tdata  <= count  + 8'd1;
                    tlast  <= (count + 8'd1 == 8'd255);
                end
            end
        end
    end

endmodule

`default_nettype wire
