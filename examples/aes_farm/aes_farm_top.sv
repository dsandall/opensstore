`default_nettype none
`include "aes_farm_config.svh"
module aes_farm_top(
    input wire clk, input wire rst,
    output wire [3:0] led, output wire [3:0] jc
);
    localparam int N = `AES_FARM_N;
    localparam logic [127:0] PT = 128'h00112233445566778899aabbccddeeff;
    localparam logic [127:0] CT = 128'h69c4e0d86a7b0430d8cdb78070b4c55a;
    wire bufg; BUFG bufgctrl(.I(clk), .O(bufg));
    logic [31:0] in_word;
    logic [31:0] plaintext_word;
    logic in_we;
    wire [31:0] out_word [N];
    wire out_we [N];
    genvar i;
    generate
        for (i=0; i<N; i=i+1) begin: cores
            aes_core_gen u_core(.clk(bufg), .in_word(in_word), .in_we(in_we),
                                .out_word(out_word[i]), .out_we(out_we[i]));
        end
    endgenerate

    logic [127:0] got [N];
    logic [2:0] output_count [N];
    logic got_done [N];
    logic [2:0] drive_count;
    logic [3:0] warmup;
    logic [2:0] state;
    logic pass, fail, done, running, all_done, all_ok;
    localparam logic [2:0] S_WARM=0, S_DRIVE=1, S_WAIT=2, S_DONE=3;
    always_comb begin
        case (drive_count)
            0: plaintext_word = PT[127:96]; 1: plaintext_word = PT[95:64];
            2: plaintext_word = PT[63:32]; default: plaintext_word = PT[31:0];
        endcase
        all_done = 1; all_ok = 1;
        for (int k=0; k<N; k=k+1) begin
            all_done &= got_done[k];
            all_ok &= (got[k] == CT);
        end
    end
    always_ff @(posedge bufg) begin
        if (rst) begin
            state <= S_WARM; warmup <= 0; drive_count <= 0; in_word <= 0; in_we <= 0;
            pass <= 0; fail <= 0; done <= 0; running <= 0;
            for (int k=0; k<N; k=k+1) begin got[k] <= 0; output_count[k] <= 0; got_done[k] <= 0; end
        end else begin
            in_we <= 0;
            running <= state != S_WARM && state != S_DONE;
            for (int k=0; k<N; k=k+1) if (out_we[k] && !got_done[k]) begin
                got[k] <= {got[k][95:0], out_word[k]};
                output_count[k] <= output_count[k] + 1'b1;
                if (output_count[k] == 3) got_done[k] <= 1;
            end
            case (state)
                S_WARM: if (warmup == 15) state <= S_DRIVE; else warmup <= warmup + 1'b1;
                S_DRIVE: begin in_we <= 1; in_word <= plaintext_word; if (drive_count == 3) state <= S_WAIT;
                               drive_count <= drive_count + 1'b1; end
                S_WAIT: if (all_done) state <= S_DONE;
                S_DONE: begin done <= 1; pass <= all_ok; fail <= !all_ok; end
                default: state <= S_WARM;
            endcase
        end
    end
    assign led = {running, done, fail, pass};
    assign jc = {running, done, fail, pass};
endmodule
`default_nettype wire
