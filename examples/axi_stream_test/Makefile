FRONTEND_PLAN_JSON := split_flow.json

include ../shortshift.mk

# Vanilla-Verilog lint target. Compiles the integrated design (the same normal,
# Vivado-compilable sources the frontend discovers) under iverilog with an
# inline BUFG stub. iverilog tolerates the SHORTSHIFT_* attributes — they are
# consumed by the module-gen frontend, not the simulator.
.PHONY: verilog-lint
verilog-lint:
	@stub="$$(mktemp /tmp/iverilog_xilinx_stubs.XXXXXX.v)"; \
	trap 'rm -f "$$stub"' EXIT; \
	printf '%s\n' \
	'`default_nettype none' \
	'' \
	'module BUFG (input wire I, output wire O);' \
	'    assign O = I;' \
	'endmodule' \
	'' \
	'`default_nettype wire' > "$$stub"; \
	iverilog -g2012 -o /tmp/axi_stream_test_sim_check \
	    axi_stream_gen.v axi_stream_check.v axi_stream_test.v "$$stub"
