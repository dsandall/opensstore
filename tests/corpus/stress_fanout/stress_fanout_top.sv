`default_nettype none
`ifndef STRESS_CHECK_COUNT
`define STRESS_CHECK_COUNT 28'd150_000_000
`endif
module stress_fanout_top(input wire clk,input wire rst,output wire [3:0] led,output wire [3:0] jc);
    localparam int N=12, TAPS=8;
    wire bufg; BUFG b(.I(clk),.O(bufg));
    wire [63:0] source_data; wire [7:0] echo[N];
    fanout_source u_source(.clk(bufg),.data_out(source_data));
    genvar g; generate for(g=0;g<N;g=g+1) begin:sinks
        fanout_sink u_sink(.clk(bufg),.data_in(source_data),.echo(echo[g]));
    end endgenerate
    logic [7:0] history[TAPS]; logic [TAPS-1:0] match[N]; logic [27:0] count;
    logic [4:0] warmup; logic pass,fail,done,running,all_ok;
    function automatic [7:0] fold(input [63:0] x); fold=x[7:0]^x[15:8]^x[23:16]^x[31:24]^x[39:32]^x[47:40]^x[55:48]^x[63:56]; endfunction
    always_ff @(posedge bufg) begin
      if(rst) begin count<=0;warmup<=0;pass<=0;fail<=0;done<=0;running<=0;
        for(int i=0;i<TAPS;i++) history[i]<=0; for(int i=0;i<N;i++) match[i]<='1;
      end else if(!done) begin running<=1;
        if(warmup<12) begin warmup<=warmup+1; for(int i=0;i<N;i++) match[i]<='1; end
        else begin for(int i=0;i<N;i++) for(int k=0;k<TAPS;k++) match[i][k]<=match[i][k]&(echo[i]==history[k]);
          if(count==`STRESS_CHECK_COUNT-1) begin all_ok=1;for(int i=0;i<N;i++)all_ok&=|match[i];pass<=all_ok;fail<=!all_ok;done<=1;running<=0;end else count<=count+1; end
        for(int i=TAPS-1;i>0;i--)history[i]<=history[i-1];history[0]<=fold(source_data);
      end
    end
    assign led={fail,pass,echo[0][0],source_data[0]};assign jc={running,done,fail,pass};
endmodule
`default_nettype wire
