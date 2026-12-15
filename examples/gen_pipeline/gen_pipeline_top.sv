`default_nettype none
`include "gen_pipeline_config.svh"
`ifndef GEN_PIPELINE_CHECK_COUNT
`define GEN_PIPELINE_CHECK_COUNT 28'd150_000_000
`endif
module gen_pipeline_top(input wire clk, input wire rst, output wire [3:0] led, output wire [3:0] jc);
    localparam int N = `GEN_PIPELINE_N;
    localparam int TAPS = 16;
    wire bufg; BUFG bufgctrl(.I(clk), .O(bufg));
    wire [7:0] data [N-1];
    wire gate [N-1];
    wire [7:0] final_data;
    wire beacon;
    pipeline_head u_head(.clk(bufg), .data_out(data[0]), .gate_out(gate[0]));
    genvar g;
    generate
        for (g=1; g<N-1; g=g+1) begin: relays
            pipeline_relay u_relay(.clk(bufg), .data_in(data[g-1]), .gate_in(gate[g-1]),
                                   .data_out(data[g]), .gate_out(gate[g]));
        end
    endgenerate
    pipeline_tail u_tail(.clk(bufg), .data_in(data[N-2]), .gate_in(gate[N-2]),
                         .data_out(final_data), .beacon(beacon));
    logic [7:0] history [TAPS];
    logic [TAPS-1:0] match;
    logic [7:0] in_hi, in_lo, out_hi, out_lo;
    logic [4:0] warmup;
    logic [27:0] count;
    logic beacon_hi, beacon_lo, gate_hi, gate_lo;
    logic pass, fail, done, running;
    always_ff @(posedge bufg) begin
        if (rst) begin
            for (int i=0; i<TAPS; i=i+1) history[i] <= 0;
            match <= '1; in_hi <= 0; in_lo <= 0; out_hi <= 0; out_lo <= 0;
            warmup <= 0; count <= 0; beacon_hi <= 0; beacon_lo <= 0; gate_hi <= 0; gate_lo <= 0;
            pass <= 0; fail <= 0; done <= 0; running <= 0;
        end else if (!done) begin
            running <= 1;
            if (warmup != 20) begin warmup <= warmup + 1'b1; match <= '1; end
            else begin
                for (int i=0; i<TAPS; i=i+1) match[i] <= match[i] & (final_data == history[i]);
                in_hi <= in_hi | data[0]; in_lo <= in_lo | ~data[0];
                out_hi <= out_hi | final_data; out_lo <= out_lo | ~final_data;
                beacon_hi <= beacon_hi | beacon; beacon_lo <= beacon_lo | ~beacon;
                gate_hi <= gate_hi | gate[0]; gate_lo <= gate_lo | ~gate[0];
                if (count == `GEN_PIPELINE_CHECK_COUNT - 1'b1) begin
                    pass <= (|match) && (&(in_hi & in_lo)) && (&(out_hi & out_lo))
                            && beacon_hi && beacon_lo && gate_hi && gate_lo;
                    fail <= !((|match) && (&(in_hi & in_lo)) && (&(out_hi & out_lo))
                            && beacon_hi && beacon_lo && gate_hi && gate_lo);
                    done <= 1; running <= 0;
                end else count <= count + 1'b1;
            end
            for (int i=TAPS-1; i>0; i=i-1) history[i] <= history[i-1];
            history[0] <= data[0];
        end
    end
    assign led = {fail, pass, final_data[0], data[0][0]};
    assign jc = {running, done, fail, pass};
endmodule
`default_nettype wire
