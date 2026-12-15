// AXI-Stream self-test top module.
//
// Internally connects a stream generator to a stream checker.  The generator
// sends bytes 0-255; the checker verifies the sequence while exercising
// backpressure (tready toggles every cycle).  Results are driven on Pmod JC
// and mirrored to the four LEDs.
//
// JC / LED pin mapping (read by mega-tester on Arduino pins 2-5):
//   jc[0] / led[0] — PASS    HIGH = all 256 bytes matched          (success)
//   jc[1] / led[1] — FAIL    HIGH = mismatch detected (latched)    (failure)
//   jc[2] / led[2] — DONE    HIGH = test has completed
//   jc[3] / led[3] — RUNNING HIGH = test is in progress
//
// Unloaded / un-flashed pins float LOW, so PASS=0 is unambiguously not-success.

module axi_stream_test (
    input  wire       clk,
    input  wire       rst,  // active-high, driven by Arduino via JC pin 7
    output wire [3:0] led,
    output wire [3:0] jc
);

  wire bufg;
  BUFG bufgctrl (
      .I(clk),
      .O(bufg)
  );  // global clock buffer (Xilinx primitive)

  // Internal AXI-Stream bus
  wire [7:0] tdata;
  wire       tvalid;
  wire       tready;
  wire       tlast;

  // Status signals from submodules
  wire       chk_pass;
  wire       chk_fail;

  (* SHORTSHIFT_GEN = "gen" *)
  axi_stream_gen gen (
      .clk   (bufg),
      .rst   (rst),
      .tdata (tdata),
      .tvalid(tvalid),
      .tready(tready),
      .tlast (tlast),
      .done  ()         // unused; test completion is signalled via chk_pass/fail
  );

  axi_stream_check chk (
      .clk   (bufg),
      .rst   (rst),
      .tdata (tdata),
      .tvalid(tvalid),
      .tready(tready),
      .tlast (tlast),
      .pass  (chk_pass),
      .fail  (chk_fail)
  );

  // Output registers: start LOW, latch on completion
  reg pass_r = 1'b0;
  reg fail_r = 1'b0;
  reg done_r = 1'b0;
  reg running_r = 1'b0;

  always @(posedge bufg) begin
    if (rst) begin
      pass_r    <= 1'b0;
      fail_r    <= 1'b0;
      done_r    <= 1'b0;
      running_r <= 1'b0;
    end else if (!done_r) begin
      running_r <= 1'b1;
      if (chk_pass) begin
        pass_r    <= 1'b1;
        done_r    <= 1'b1;
        running_r <= 1'b0;
      end else if (chk_fail) begin
        fail_r    <= 1'b1;
        done_r    <= 1'b1;
        running_r <= 1'b0;
      end
    end
  end

  assign jc[0] = pass_r;
  assign jc[1] = fail_r;
  assign jc[2] = done_r;
  assign jc[3] = running_r;

  assign led   = jc;  // mirror to board LEDs for visual debugging

endmodule
